use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use git_engine::{CodeIndexReader, IndexableFile, repository_metadata};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use shared_types::QuotaClaim;
use store::engine::RecordVersion;
use store::{CodeIndexNamespace, SpaceHash, SqlStore};
use team_docs::{CodeIndexPart, SharedCodeBlob, SpaceId};

use super::build::{Batch, count, survey};
use super::{
    CodeIndexService, generated, holds_config_secret, namespace, poisoned, secret_lines,
    stored_files,
};
use crate::blocking::run_blocking;
use crate::multiplan::now_ms;
use crate::space_log::SpaceLog;
use crate::space_replica::SpaceReplica;
use crate::team_identity::trust_scope_at;

const OPERATION: &str = "code_index_share";
const MAX_FETCHED_PARTS: usize = 256;
const MAX_FETCHED_BYTES: usize = 64 * 1024 * 1024;
const MAX_PUBLISHED_PARTS: usize = 256;
const PARTS_PER_NAMING: usize = 32;
const REFUSED_PART: &str = "a shared code index part was refused";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodeShareReport {
    pub fetched: u32,
    pub refused: u32,
    pub published: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeShare {
    Off,
    Unavailable,
    Shared(CodeShareReport),
    BecameFull(CodeShareReport),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Room {
    Unknown,
    Free,
    Full,
}

#[derive(PartialEq)]
pub(super) struct SharedTree {
    namespace: CodeIndexNamespace,
    space: SpaceId,
    version: RecordVersion,
    tree: Option<String>,
}

struct LocalCode {
    state: SharedTree,
    files: Vec<IndexableFile>,
    covered: HashSet<String>,
    room: bool,
}

fn shared_space(sql: &SqlStore, repo_path: &str) -> Result<Option<SpaceId>> {
    let scope = trust_scope_at(sql, repo_path)?;
    let Some(link) = store::get_space_link(sql, &scope)? else {
        return Ok(None);
    };
    Ok(store::shares_code_index(sql, &link.space)?.then(|| SpaceId::from_bytes(link.space)))
}

fn shareable_blob(
    reader: &CodeIndexReader,
    file: &IndexableFile,
) -> Result<Option<SharedCodeBlob>> {
    let source = match reader.text(&file.blob_oid) {
        Err(Error::CodeIndexSkipped { .. }) => return Ok(None),
        source => source?,
    };
    let lines: Vec<&str> = source.lines().collect();
    if generated::is_generated_text(&source)
        || secret_lines(&lines).contains(&true)
        || holds_config_secret(&file.path, &lines)
    {
        return Ok(None);
    }
    let mut batch = Batch::default();
    batch.add(file, &source)?;
    let filled = !batch.segment.chunks.is_empty();
    Ok(filled.then(|| batch.into_shared(file.blob_oid.clone())))
}

impl CodeIndexService {
    pub fn code_share_due(&self, sql: &SqlStore, repo_path: &str) -> Result<Option<SpaceId>> {
        let Some(space) = shared_space(sql, repo_path)? else {
            return Ok(None);
        };
        let state = self.shared_tree(repo_path, space)?;
        let known = self.shared.lock().map_err(|_| poisoned())?.contains(&state);
        Ok((!known).then_some(space))
    }

    fn shared_tree(&self, repo_path: &str, space: SpaceId) -> Result<SharedTree> {
        let namespace = namespace(repository_metadata(repo_path)?.common());
        let tree = CodeIndexReader::open(repo_path)?.head_tree()?;
        let version = self.store()?.view(namespace)?.version();
        Ok(SharedTree { namespace, space, version, tree })
    }

    fn local_code(&self, repo_path: &str, space: SpaceId) -> Result<LocalCode> {
        let state = self.shared_tree(repo_path, space)?;
        let store = self.store()?;
        let reader = CodeIndexReader::open(repo_path)?;
        let view = store.view(state.namespace)?;
        let tree = state.tree.as_deref();
        let listed = stored_files(store, &view, &reader, state.namespace, tree)?;
        let mut seen = HashSet::new();
        let mut files = Vec::with_capacity(listed.len());
        for file in listed {
            if !reader.is_ignored(&file.path)? && seen.insert(file.blob_oid.clone()) {
                files.push(file);
            }
        }
        let (_, covered) = survey(&view, &files)?;
        Ok(LocalCode { room: view.has_room(), state, files, covered })
    }

    fn import_parts(
        &self,
        repo_path: &str,
        namespace: CodeIndexNamespace,
        parts: Vec<SharedCodeBlob>,
    ) -> Result<u32> {
        let reader = CodeIndexReader::open(repo_path)?;
        let mut batch = Batch::default();
        let mut taken = 0;
        for part in parts {
            match reader.text(&part.oid) {
                Err(Error::CodeIndexSkipped { .. }) => {}
                source => batch.take(part, &source?)?,
            }
            if batch.is_full() {
                taken += count(batch.segment.blobs.len())?;
                if !self.append_batch(namespace, std::mem::take(&mut batch))? {
                    return Ok(taken);
                }
            }
        }
        if !batch.segment.blobs.is_empty() {
            taken += count(batch.segment.blobs.len())?;
            self.append_batch(namespace, batch)?;
        }
        Ok(taken)
    }

    fn append_batch(&self, namespace: CodeIndexNamespace, batch: Batch) -> Result<bool> {
        let Batch { segment, postings, .. } = batch;
        self.store()?.append(namespace, &segment, postings, &[], now_ms()?)
    }

    fn note_room(&self, space: SpaceId, room: Room) -> Result<bool> {
        let mut full = self.full.lock().map_err(|_| poisoned())?;
        let known = full.iter().position(|held| *held == space);
        match (room, known) {
            (Room::Full, None) => {
                full.push(space);
                return Ok(true);
            }
            (Room::Free, Some(position)) => {
                full.swap_remove(position);
            }
            _ => {}
        }
        Ok(false)
    }

    fn remember_shared(&self, mut state: SharedTree) -> Result<()> {
        state.version = self.store()?.view(state.namespace)?.version();
        let mut shared = self.shared.lock().map_err(|_| poisoned())?;
        shared.retain(|known| known.namespace != state.namespace);
        shared.push(state);
        Ok(())
    }
}

async fn blocking<T: Send + 'static>(
    index: &Arc<CodeIndexService>,
    work: impl FnOnce(&CodeIndexService) -> Result<T> + Send + 'static,
) -> Result<T> {
    let index = Arc::clone(index);
    run_blocking(OPERATION, move || work(&index)).await
}

fn only_part(mut blobs: Vec<SharedCodeBlob>, oid: &str) -> Option<SharedCodeBlob> {
    blobs.pop().filter(|blob| blobs.is_empty() && blob.oid == oid)
}

fn refusal(error: &Error) -> Option<RelayRefusal> {
    match error {
        Error::RelaySpace { reason: RelaySpaceError::Relay(refusal) } => Some(*refusal),
        _ => None,
    }
}

pub async fn share_code_index(
    index: Arc<CodeIndexService>,
    replica: &mut SpaceReplica,
    log: &mut dyn SpaceLog,
    repo_path: String,
) -> Result<CodeShare> {
    let space = replica.space();
    let sql = replica.store()?;
    let path = repo_path.clone();
    if blocking(&index, move |index| index.code_share_due(&sql, &path)).await? != Some(space) {
        return Ok(CodeShare::Off);
    }
    if !log.shares_code_index() {
        return Ok(CodeShare::Unavailable);
    }
    let path = repo_path.clone();
    let local = blocking(&index, move |index| index.local_code(&path, space)).await?;
    let LocalCode { state, files, covered, room } = local;
    let oids: Vec<String> = files.iter().map(|file| file.blob_oid.clone()).collect();
    let ids = replica
        .run(move |open| {
            oids.iter().map(|oid| CodeIndexPart::id(&open.keys, oid)).collect::<Result<Vec<_>>>()
        })
        .await?;
    let held: HashMap<SpaceHash, SpaceHash> =
        log.index_get(space, &ids).await?.into_iter().collect();
    let mut report = CodeShareReport::default();
    let mut wanted = Vec::new();
    let mut missing = Vec::new();
    for (file, id) in files.into_iter().zip(ids) {
        match (held.get(&id), covered.contains(&file.blob_oid)) {
            (Some(hash), false) if room => wanted.push((file.blob_oid, *hash)),
            (None, true) => missing.push((id, file)),
            _ => {}
        }
    }
    let mut limited = wanted.len() > MAX_FETCHED_PARTS;
    let mut parts = Vec::new();
    let mut received = 0;
    for (oid, hash) in wanted.into_iter().take(MAX_FETCHED_PARTS) {
        if received >= MAX_FETCHED_BYTES {
            limited = true;
            break;
        }
        let bytes = log.get(space, hash).await?;
        received += bytes.len();
        let opened = replica
            .run(move |open| match CodeIndexPart::open(&bytes, &open.keys) {
                Ok(blobs) => Ok(only_part(blobs, &oid)),
                Err(error) => {
                    tracing::warn!(%error, "{REFUSED_PART}");
                    Ok(None)
                }
            })
            .await?;
        match opened {
            Some(part) => parts.push(part),
            None => report.refused += 1,
        }
    }
    let offered = count(parts.len())?;
    let (path, namespace) = (repo_path.clone(), state.namespace);
    report.fetched =
        blocking(&index, move |index| index.import_parts(&path, namespace, parts)).await?;
    report.refused += offered.saturating_sub(report.fetched);
    let path = repo_path.clone();
    let (built, more) = run_blocking(OPERATION, move || {
        let reader = CodeIndexReader::open(&path)?;
        let mut built = Vec::new();
        let mut missing = missing.into_iter();
        for (id, file) in missing.by_ref() {
            if let Some(blob) = shareable_blob(&reader, &file)? {
                built.push((id, blob));
            }
            if built.len() == MAX_PUBLISHED_PARTS {
                break;
            }
        }
        Ok((built, missing.next().is_some()))
    })
    .await?;
    limited |= more;
    let sealed = replica
        .run(move |open| {
            let mut sealed = Vec::with_capacity(built.len());
            for (id, blob) in built {
                match CodeIndexPart::seal(&open.keys, &open.identity, vec![blob]) {
                    Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge }) => {}
                    bytes => sealed.push((id, bytes?)),
                }
            }
            Ok(sealed)
        })
        .await?;
    let sql = replica.store()?;
    let Some((published, room)) = publish_parts(log, space, (sql, repo_path), sealed).await? else {
        return Ok(CodeShare::Off);
    };
    report.published = published;
    let became_full = index.note_room(space, room)?;
    if !limited && room != Room::Full {
        blocking(&index, move |index| index.remember_shared(state)).await?;
    }
    Ok(match became_full {
        true => CodeShare::BecameFull(report),
        false => CodeShare::Shared(report),
    })
}

async fn publish_parts(
    log: &mut dyn SpaceLog,
    space: SpaceId,
    (sql, repo_path): (Arc<SqlStore>, String),
    sealed: Vec<(SpaceHash, Vec<u8>)>,
) -> Result<Option<(u32, Room)>> {
    let mut published = 0;
    let mut room = Room::Unknown;
    for group in sealed.chunks(PARTS_PER_NAMING) {
        let (sql, path) = (Arc::clone(&sql), repo_path.clone());
        if run_blocking(OPERATION, move || shared_space(&sql, &path)).await? != Some(space) {
            return Ok(None);
        }
        let named = match log.index_put(space, &[]).await {
            Ok(()) => name_parts(log, space, group).await,
            Err(error) => Err(error),
        };
        match named {
            Ok(named) => {
                published += named;
                room = Room::Free;
            }
            Err(error) => match refusal(&error) {
                Some(RelayRefusal::Forbidden) => break,
                Some(RelayRefusal::IndexFull) => return Ok(Some((published, Room::Full))),
                _ => return Err(error),
            },
        }
    }
    Ok(Some((published, room)))
}

async fn name_parts(
    log: &mut dyn SpaceLog,
    space: SpaceId,
    group: &[(SpaceHash, Vec<u8>)],
) -> Result<u32> {
    let mut named = Vec::with_capacity(group.len());
    for (id, bytes) in group {
        named.push((*id, log.put(space, bytes, QuotaClaim::Normal).await?));
    }
    log.index_put(space, &named).await?;
    count(named.len())
}
