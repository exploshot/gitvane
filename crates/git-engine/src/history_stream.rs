use std::collections::{BinaryHeap, HashMap, HashSet};

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{CommitNode, GraphSeedFilter};

use crate::commit_graph::commit_node;
use crate::repository::git_err;
use crate::{capture_commit_graph_refs_filtered, CommitGraphRefSnapshot};

const OPERATION: &str = "stream_commit_history";
const ID_VERSION: &str = "gitvane-history-kahn-v1";
const MAX_BATCH_NODES: usize = 10_000;
const MAX_NODE_JSON_BYTES: usize = 1024 * 1024;
const MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;
const INVALID_BATCH: &str = "history batch size is outside the allowed range";
const CHANGED_REFS: &str = "repository references changed while capturing history";
const INVALID_ORDER: &str = "history topology could not be ordered completely";
const INVALID_COMMITTER: &str = "history commit has an invalid committer timestamp";
const UNDATED_TIMESTAMP: i64 = 0;
const OVERSIZED_COMMIT: &str = "history commit exceeds the bounded batch payload";

#[derive(Debug, Clone)]
pub struct CommitHistorySnapshot {
    selected: CommitGraphRefSnapshot,
    all_refs: CommitGraphRefSnapshot,
    identity: String,
}
impl CommitHistorySnapshot {
    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn repository_id(&self) -> &str {
        self.selected.repository_id()
    }
    pub fn refs(&self) -> &CommitGraphRefSnapshot {
        &self.selected
    }
}

pub fn capture_commit_history_snapshot<F>(
    repo_path: &str,
    filter: Option<&GraphSeedFilter>,
    mut checkpoint: F,
) -> Result<CommitHistorySnapshot, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    checkpoint()?;
    let before = capture_commit_graph_refs_filtered(repo_path, None)?;
    checkpoint()?;
    let selected = match filter {
        Some(filter) => capture_commit_graph_refs_filtered(repo_path, Some(filter))?,
        None => before.clone(),
    };
    checkpoint()?;
    let after = capture_commit_graph_refs_filtered(repo_path, None)?;
    let before_tips =
        before.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect::<HashSet<_>>();
    if before != after
        || selected.tips().iter().any(|tip| {
            !before_tips.contains(&(tip.name(), tip.target_oid()))
                && !filter.and_then(|value| value.solo_ref.as_deref()).is_some_and(|solo| {
                    crate::validation::is_canonical_oid(solo)
                        && tip.name() == solo
                        && tip.target_oid() == solo
                })
        })
    {
        return Err(invalid(CHANGED_REFS));
    }
    let mut shallow = selected.shallow_boundaries().collect::<Vec<_>>();
    shallow.sort_unstable();
    let mut hidden =
        filter.map(|filter| filter.hidden_refs.clone()).into_iter().flatten().collect::<Vec<_>>();
    hidden.sort_unstable();
    hidden.dedup();
    let all_tips =
        before.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect::<Vec<_>>();
    let selected_tips =
        selected.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect::<Vec<_>>();
    let encoded = serde_json::to_vec(&(
        ID_VERSION,
        selected.repository_id(),
        all_tips,
        selected_tips,
        shallow,
        hidden,
        filter.and_then(|filter| filter.solo_ref.as_deref()),
    ))
    .map_err(|error| invalid(&error.to_string()))?;
    let identity = Oid::hash_object(ObjectType::Blob, &encoded)
        .map_err(|error| git_err(OPERATION, error))?
        .to_string();
    checkpoint()?;
    Ok(CommitHistorySnapshot { selected, all_refs: before, identity })
}

const FIRST_PARENT_OPERATION: &str = "stream_first_parent_history";
const MAX_PIN_REF_BYTES: usize = 1024;

impl CommitHistorySnapshot {
    pub fn bound_pin_tip(&self, full_name: &str, expected_tip: &str) -> Result<Oid, Error> {
        if full_name.len() > MAX_PIN_REF_BYTES
            || !full_name.starts_with("refs/")
            || !git2::Reference::is_valid_name(full_name)
        {
            return Err(invalid("invalid pinned reference name"));
        }
        let expected =
            Oid::from_str(expected_tip).map_err(|_| invalid("invalid pinned commit OID"))?;
        if expected.to_string() != expected_tip {
            return Err(invalid("pinned commit OID is not canonical"));
        }
        let tip = self
            .all_refs
            .tips()
            .iter()
            .find(|tip| tip.name() == full_name)
            .ok_or_else(|| invalid("pinned reference is absent from captured history"))?;
        if tip.target_oid() != expected_tip {
            return Err(invalid("pinned reference does not match captured commit"));
        }
        Ok(expected)
    }
}

pub fn stream_first_parent_history<C, E>(
    snapshot: &CommitHistorySnapshot,
    full_name: &str,
    expected_tip: &str,
    mut checkpoint: C,
    mut emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    E: FnMut(Oid) -> Result<(), Error>,
{
    checkpoint()?;
    let mut current = snapshot.bound_pin_tip(full_name, expected_tip)?;
    let shallow = snapshot
        .all_refs
        .shallow_boundaries()
        .map(Oid::from_str)
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
    checkpoint()?;
    let repo = Repository::open(snapshot.repository_id())
        .map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
    let odb = repo.odb().map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
    let mut count = 0u64;
    loop {
        checkpoint()?;
        let (bytes, kind) =
            odb.read_header(current).map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
        if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        checkpoint()?;
        let object = odb.read(current).map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
        if object.kind() != ObjectType::Commit || object.data().len() > MAX_BATCH_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        let parents = parents_from_bytes(object.data())?;
        checkpoint()?;
        emit(current)?;
        count = count.checked_add(1).ok_or_else(|| invalid("first-parent population overflow"))?;
        checkpoint()?;
        if shallow.contains(&current) {
            break;
        }
        match parents.first() {
            Some(parent) => current = *parent,
            None => break,
        }
    }
    checkpoint()?;
    Ok(count)
}

struct Metadata {
    timestamp: Option<i64>,
    children: usize,
    expected_parents: Option<Oid>,
}

fn contains_metadata(metadata: &HashMap<Oid, Metadata>, sha: &str) -> Result<bool, Error> {
    let oid = Oid::from_str(sha).map_err(|error| git_err(OPERATION, error))?;
    Ok(metadata.contains_key(&oid))
}

pub fn stream_commit_history<C, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode]) -> Result<(), Error>,
{
    stream_commit_history_with_progress(snapshot, batch_size, checkpoint, |_| Ok(()), emit)
}

pub fn stream_commit_history_with_progress<C, P, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    mut emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode]) -> Result<(), Error>,
{
    stream_commit_history_with_membership(
        snapshot,
        batch_size,
        checkpoint,
        population_ready,
        |start, nodes, _| emit(start, nodes),
    )
}

pub fn stream_commit_history_with_membership<C, P, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    stream_commit_history_inner(snapshot, batch_size, checkpoint, population_ready, None, emit)
}

pub fn stream_commit_history_with_membership_ready<C, P, M, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    mut membership_ready: M,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    M: FnMut(HashSet<String>) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    stream_commit_history_inner(
        snapshot,
        batch_size,
        checkpoint,
        population_ready,
        Some(&mut membership_ready),
        emit,
    )
}

fn stream_commit_history_inner<C, P, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    mut checkpoint: C,
    mut population_ready: P,
    mut membership_ready: Option<&mut dyn FnMut(HashSet<String>) -> Result<(), Error>>,
    mut emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    if batch_size == 0 || batch_size > MAX_BATCH_NODES {
        return Err(invalid(INVALID_BATCH));
    }
    checkpoint()?;
    let repository =
        Repository::open(snapshot.repository_id()).map_err(|error| git_err(OPERATION, error))?;
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    let shallow = snapshot
        .selected
        .shallow_boundaries()
        .map(Oid::from_str)
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| git_err(OPERATION, error))?;
    let mut pending = snapshot
        .selected
        .tips()
        .iter()
        .map(|tip| Oid::from_str(tip.target_oid()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| git_err(OPERATION, error))?;
    let mut metadata =
        match accelerated_metadata(&repository, &pending, !shallow.is_empty(), &mut checkpoint)? {
            Some(metadata) => metadata,
            None => {
                let mut metadata = HashMap::<Oid, Metadata>::new();
                let mut boundary_parents = Vec::new();
                while let Some(oid) = pending.pop() {
                    checkpoint()?;
                    if metadata.get(&oid).is_some_and(|entry| entry.timestamp.is_some()) {
                        continue;
                    }
                    let (bytes, kind) =
                        odb.read_header(oid).map_err(|error| git_err(OPERATION, error))?;
                    if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
                        return Err(invalid(OVERSIZED_COMMIT));
                    }
                    let object = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
                    let timestamp = immutable_timestamp(object.data())?;
                    let entry = metadata.entry(oid).or_insert(Metadata {
                        timestamp: None,
                        children: 0,
                        expected_parents: None,
                    });
                    entry.timestamp = Some(timestamp);
                    for parent in parents_from_bytes(object.data())? {
                        if shallow.contains(&oid) {
                            boundary_parents.push(parent);
                            continue;
                        }
                        let entry = metadata.entry(parent).or_insert(Metadata {
                            timestamp: None,
                            children: 0,
                            expected_parents: None,
                        });
                        entry.children =
                            entry.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
                        if entry.timestamp.is_none() {
                            pending.push(parent);
                        }
                    }
                }
                for parent in boundary_parents {
                    checkpoint()?;
                    if let Some(entry) = metadata.get_mut(&parent) {
                        entry.children =
                            entry.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
                    }
                }
                metadata
            }
        };
    let population = metadata.len();
    checkpoint()?;
    if let Some(ready) = membership_ready.as_mut() {
        ready(metadata.keys().map(Oid::to_string).collect())?;
    }
    population_ready(population as u64)?;
    let mut ready = BinaryHeap::new();
    for (oid, entry) in &metadata {
        checkpoint()?;
        let timestamp = entry.timestamp.ok_or_else(|| invalid(INVALID_ORDER))?;
        if entry.children == 0 {
            ready.push((timestamp, *oid));
        }
    }
    let mut batch = Vec::with_capacity(batch_size);
    let mut batch_bytes = 0usize;
    let mut emitted = 0u64;
    while let Some((_, oid)) = ready.pop() {
        checkpoint()?;
        let mut node = commit_node(&repository, oid)?;
        let object = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
        if object.kind() != ObjectType::Commit || object.data().len() > MAX_BATCH_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        let parents = parents_from_bytes(object.data())?;
        #[cfg(unix)]
        if let Some(entry) = metadata.get(&oid) {
            if let Some(expected) = entry.expected_parents {
                crate::history_topology::validate_object(
                    oid,
                    object.data(),
                    immutable_timestamp(object.data())?,
                    &parents,
                    entry.timestamp,
                    expected,
                )?;
            }
        }
        node.parents = parents.iter().map(Oid::to_string).collect();
        let encoded_size =
            serde_json::to_vec(&node).map_err(|error| invalid(&error.to_string()))?.len();
        if encoded_size > MAX_NODE_JSON_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        if !batch.is_empty()
            && (batch.len() == batch_size || batch_bytes + encoded_size > MAX_BATCH_BYTES)
        {
            checkpoint()?;
            let contains = |sha: &str| contains_metadata(&metadata, sha);
            emit(emitted, &batch, &contains)?;
            emitted =
                emitted.checked_add(batch.len() as u64).ok_or_else(|| invalid(INVALID_ORDER))?;
            batch.clear();
            batch_bytes = 0;
            checkpoint()?;
        }
        for parent in &node.parents {
            let parent = Oid::from_str(parent).map_err(|error| git_err(OPERATION, error))?;
            if let Some(entry) = metadata.get_mut(&parent) {
                entry.children =
                    entry.children.checked_sub(1).ok_or_else(|| invalid(INVALID_ORDER))?;
                if entry.children == 0 {
                    ready.push((entry.timestamp.ok_or_else(|| invalid(INVALID_ORDER))?, parent));
                }
            }
        }
        batch_bytes += encoded_size;
        batch.push(node);
    }
    checkpoint()?;
    if !batch.is_empty() {
        let contains = |sha: &str| contains_metadata(&metadata, sha);
        emit(emitted, &batch, &contains)?;
        emitted = emitted.checked_add(batch.len() as u64).ok_or_else(|| invalid(INVALID_ORDER))?;
    }
    if emitted != population as u64 {
        return Err(invalid(INVALID_ORDER));
    }
    checkpoint()?;
    Ok(emitted)
}

#[cfg(unix)]
fn accelerated_metadata<C>(
    repository: &Repository,
    tips: &[Oid],
    shallow: bool,
    checkpoint: &mut C,
) -> Result<Option<HashMap<Oid, Metadata>>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    if !crate::history_topology::eligible(repository, shallow)? {
        return Ok(None);
    }
    let Some(program) = crate::history_topology::executable()? else { return Ok(None) };
    let topology = crate::history_topology::read(repository, tips, checkpoint, &program)?;
    let mut metadata = HashMap::with_capacity(topology.len());
    for (id, entry) in &topology {
        checkpoint()?;
        metadata.insert(
            *id,
            Metadata {
                timestamp: Some(entry.timestamp),
                children: 0,
                expected_parents: Some(crate::history_topology::parent_fingerprint(
                    &entry.parents,
                )?),
            },
        );
    }
    for entry in topology.values() {
        checkpoint()?;
        for parent in &entry.parents {
            let parent = metadata.get_mut(parent).ok_or_else(|| invalid(INVALID_ORDER))?;
            parent.children =
                parent.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
        }
    }
    Ok(Some(metadata))
}
#[cfg(not(unix))]
fn accelerated_metadata<C>(
    _repository: &Repository,
    _tips: &[Oid],
    _shallow: bool,
    _checkpoint: &mut C,
) -> Result<Option<HashMap<Oid, Metadata>>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    Ok(None)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

fn parents_from_bytes(data: &[u8]) -> Result<Vec<Oid>, Error> {
    let mut parents = Vec::new();
    for line in data.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            break;
        }
        if let Some(parent) = line.strip_prefix(b"parent ") {
            let parent =
                std::str::from_utf8(parent).map_err(|error| invalid(&error.to_string()))?;
            parents.push(Oid::from_str(parent).map_err(|error| git_err(OPERATION, error))?);
        }
    }
    Ok(parents)
}

fn immutable_timestamp(data: &[u8]) -> Result<i64, Error> {
    let committer = data
        .split(|byte| *byte == b'\n')
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix(b"committer "))
        .ok_or_else(|| invalid(INVALID_COMMITTER))?;
    let email_end = committer
        .iter()
        .rposition(|byte| *byte == b'>')
        .ok_or_else(|| invalid(INVALID_COMMITTER))?;
    let Some(time) = committer.get(email_end + 2..) else {
        return Ok(UNDATED_TIMESTAMP);
    };
    if time.is_empty() {
        return Ok(UNDATED_TIMESTAMP);
    }
    let whitespace =
        time.iter().take_while(|byte| byte.is_ascii_whitespace() || **byte == b'\x0b').count();
    let time = &time[whitespace..];
    let digits_start = usize::from(matches!(time.first(), Some(b'+' | b'-')));
    let digits = time[digits_start..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 {
        return Err(invalid(INVALID_COMMITTER));
    }
    std::str::from_utf8(&time[..digits_start + digits])
        .map_err(|error| invalid(&error.to_string()))?
        .parse()
        .map_err(|_| invalid(INVALID_COMMITTER))
}
