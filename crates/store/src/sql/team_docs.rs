use shared_errors::{Error, Result, TeamDocumentRejection};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;

use super::team_document_peers::fresh_team_document_peer;
use crate::engine::{
    RecordKey, RecordVersion, Snapshot, TEAM_CHANGE_LOG, TEAM_DOCUMENT_BINDINGS,
    TEAM_DOCUMENT_CONTESTS, TEAM_PEER_ADDRESSES, TEAM_REPOSITORY_IDS, TEAM_SPACE_LINKS,
    TEAM_TRUSTED_DEVICES, WriteSet,
};
use crate::error::store_failure;
use crate::secure_fs::{create_private_directory, create_private_file};
use crate::sql::worker::SqlStore;

const MAX_IDENTIFIER_BYTES: usize = 256;
pub(super) const TEAM_SNAPSHOT_ID: &str = "snapshot";
const TEAM_HEAD_ID: &str = "head";
const RETIRED_REPOSITORY_SEPARATOR: char = '@';
const DOCUMENT_COPY_DIRECTORY: &str = "team-document-copies";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignOwner {
    Keep,
    Replace,
    Contest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentHolding {
    Unowned,
    Held,
    Elsewhere,
}

pub fn team_document_holding(
    store: &SqlStore,
    document: &str,
    repository: &str,
) -> Result<DocumentHolding> {
    identifier(document)?;
    identifier(repository)?;
    let binding = RecordKey::new().text(document);
    let snapshot = store.durable().snapshot()?;
    let Some(record) = snapshot.get(&TEAM_DOCUMENT_BINDINGS, &binding)? else {
        return Ok(DocumentHolding::Unowned);
    };
    if record.value != repository || snapshot.get(&TEAM_DOCUMENT_CONTESTS, &binding)?.is_some() {
        return Ok(DocumentHolding::Elsewhere);
    }
    Ok(DocumentHolding::Held)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TeamLogHead(RecordVersion);

pub struct TeamLogRead {
    pub head: TeamLogHead,
    pub changes: Vec<Vec<u8>>,
}

fn head_key(document: &str) -> RecordKey {
    RecordKey::new().text(document).text(TEAM_HEAD_ID)
}

fn head_in(snapshot: &Snapshot, document: &str) -> Result<TeamLogHead> {
    Ok(TeamLogHead(
        snapshot
            .get(&TEAM_CHANGE_LOG, &head_key(document))?
            .map_or(RecordVersion::ABSENT, |record| record.version),
    ))
}

pub(super) fn identifier(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > MAX_IDENTIFIER_BYTES {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::InvalidIdentifier });
    }
    Ok(())
}

fn trusted_key(repository: &str, device: &str) -> RecordKey {
    RecordKey::new().text(repository).text(device)
}

fn trusted_device_of(key: &RecordKey) -> Result<String> {
    key.texts()?
        .into_iter()
        .nth(1)
        .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::Decode })
}

fn retired_from(key: &RecordKey, repository: &str) -> Result<bool> {
    Ok(key.texts()?.first().is_some_and(|holder| {
        holder
            .strip_prefix(repository)
            .is_some_and(|rest| rest.starts_with(RETIRED_REPOSITORY_SEPARATOR))
    }))
}

pub fn trust_device(store: &SqlStore, repository: &str, device: &str) -> Result<()> {
    identifier(repository)?;
    identifier(device)?;
    store.durable().put(&TEAM_TRUSTED_DEVICES, &trusted_key(repository, device), &())
}

pub fn untrust_device(store: &SqlStore, repository: &str, device: &str) -> Result<bool> {
    identifier(repository)?;
    identifier(device)?;
    let key = trusted_key(repository, device);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let mut removed = false;
        let mut trusted_elsewhere = false;
        for (other, record) in snapshot.scan_prefix(&TEAM_TRUSTED_DEVICES, &RecordKey::new())? {
            if trusted_device_of(&other)? != device {
                continue;
            }
            if other == key || retired_from(&other, repository)? {
                writes.delete_if(&TEAM_TRUSTED_DEVICES, &other, record.version)?;
                removed = true;
            } else {
                trusted_elsewhere = true;
            }
        }
        if !trusted_elsewhere {
            writes.delete_prefix(&TEAM_PEER_ADDRESSES, &RecordKey::new().text(device))?;
        }
        Ok((writes, removed))
    })
}

pub fn list_trusted_devices(store: &SqlStore, repository: &str) -> Result<Vec<String>> {
    identifier(repository)?;
    store
        .durable()
        .snapshot()?
        .scan_prefix(&TEAM_TRUSTED_DEVICES, &RecordKey::new().text(repository))?
        .iter()
        .map(|(key, _)| trusted_device_of(key))
        .collect()
}

pub fn list_all_trusted_devices(store: &SqlStore) -> Result<Vec<String>> {
    let devices = store
        .durable()
        .scan(&TEAM_TRUSTED_DEVICES)?
        .iter()
        .map(|(key, _)| trusted_device_of(key))
        .collect::<Result<BTreeSet<_>>>()?;
    Ok(devices.into_iter().collect())
}

pub fn remember_team_peer_address(store: &SqlStore, device: &str, address: &str) -> Result<()> {
    identifier(device)?;
    identifier(address)?;
    store.durable().put(&TEAM_PEER_ADDRESSES, &RecordKey::new().text(device).text(address), &())
}

pub fn team_peer_addresses(store: &SqlStore) -> Result<BTreeMap<String, Vec<String>>> {
    let mut addresses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, _) in store.durable().scan(&TEAM_PEER_ADDRESSES)? {
        let mut texts = key.texts()?.into_iter();
        let (Some(device), Some(address)) = (texts.next(), texts.next()) else {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::Decode });
        };
        addresses.entry(device).or_default().push(address);
    }
    Ok(addresses)
}

fn stage_change(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    document: &str,
    change_id: &str,
    change: &[u8],
    head: TeamLogHead,
) -> Result<()> {
    if head_in(snapshot, document)? != head {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::ChangeLogMoved });
    }
    let key = RecordKey::new().text(document).text(change_id);
    writes.put_if(&TEAM_CHANGE_LOG, &head_key(document), head.0, &change_id.as_bytes().to_vec())?;
    if snapshot.get(&TEAM_CHANGE_LOG, &key)?.is_none() {
        writes.put(&TEAM_CHANGE_LOG, &key, &change.to_vec())?;
    }
    Ok(())
}

pub fn append_team_change_after(
    store: &SqlStore,
    document: &str,
    change_id: &str,
    change: &[u8],
    head: TeamLogHead,
) -> Result<()> {
    identifier(document)?;
    identifier(change_id)?;
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_change(snapshot, &mut writes, document, change_id, change, head)?;
        Ok((writes, ()))
    })
}

pub fn claim_team_document(
    store: &SqlStore,
    document: &str,
    repository: &str,
    foreign: ForeignOwner,
) -> Result<bool> {
    identifier(document)?;
    identifier(repository)?;
    let binding = RecordKey::new().text(document);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let owner = snapshot.get(&TEAM_DOCUMENT_BINDINGS, &binding)?;
        let contest = snapshot.get(&TEAM_DOCUMENT_CONTESTS, &binding)?;
        let Some(owner) = owner else {
            let absent = RecordVersion::ABSENT;
            writes.put_if(&TEAM_DOCUMENT_BINDINGS, &binding, absent, &repository.to_owned())?;
            let contested =
                foreign == ForeignOwner::Contest && !changes_in(snapshot, document)?.is_empty();
            if contested {
                writes.put(&TEAM_DOCUMENT_CONTESTS, &binding, &())?;
            }
            return Ok((writes, !contested));
        };
        if owner.value == repository && contest.is_none() {
            return Ok((writes, true));
        }
        match (foreign, contest) {
            (ForeignOwner::Replace, contest) => {
                let taken = repository.to_owned();
                writes.put_if(&TEAM_DOCUMENT_BINDINGS, &binding, owner.version, &taken)?;
                if let Some(contest) = contest {
                    writes.delete_if(&TEAM_DOCUMENT_CONTESTS, &binding, contest.version)?;
                }
                Ok((writes, true))
            }
            (ForeignOwner::Contest, None) => {
                writes.put_if(&TEAM_DOCUMENT_BINDINGS, &binding, owner.version, &owner.value)?;
                writes.put(&TEAM_DOCUMENT_CONTESTS, &binding, &())?;
                Ok((writes, false))
            }
            (ForeignOwner::Contest, Some(_)) | (ForeignOwner::Keep, _) => Ok((writes, false)),
        }
    })
}

pub fn list_team_documents_of(store: &SqlStore, repository: &str) -> Result<Vec<String>> {
    identifier(repository)?;
    let mut documents = Vec::new();
    for (binding, owner) in store.durable().scan(&TEAM_DOCUMENT_BINDINGS)? {
        if owner.value == repository {
            documents.extend(binding.texts()?);
        }
    }
    Ok(documents)
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReboundTeamDocuments {
    pub documents: Vec<String>,
    pub contested: Vec<String>,
}

pub fn rebind_team_documents(
    store: &SqlStore,
    from: &str,
    to: &str,
) -> Result<ReboundTeamDocuments> {
    identifier(from)?;
    identifier(to)?;
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let moved = stage_rebind(snapshot, &mut writes, from, to)?;
        Ok((writes, moved))
    })
}

fn stage_rebind(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    from: &str,
    to: &str,
) -> Result<ReboundTeamDocuments> {
    let mut moved = ReboundTeamDocuments::default();
    for (binding, owner) in snapshot.scan_prefix(&TEAM_DOCUMENT_BINDINGS, &RecordKey::new())? {
        if owner.value != from {
            continue;
        }
        writes.put_if(&TEAM_DOCUMENT_BINDINGS, &binding, owner.version, &to.to_owned())?;
        let contested = snapshot.get(&TEAM_DOCUMENT_CONTESTS, &binding)?.is_some();
        let list = if contested { &mut moved.contested } else { &mut moved.documents };
        list.extend(binding.texts()?);
    }
    for (trusted, record) in
        snapshot.scan_prefix(&TEAM_TRUSTED_DEVICES, &RecordKey::new().text(from))?
    {
        writes.delete_if(&TEAM_TRUSTED_DEVICES, &trusted, record.version)?;
        writes.put(&TEAM_TRUSTED_DEVICES, &trusted_key(to, &trusted_device_of(&trusted)?), &())?;
    }
    Ok(moved)
}

pub fn recognise_team_repository(store: &SqlStore, repository: &str, id: &str) -> Result<()> {
    identifier(repository)?;
    identifier(id)?;
    let key = RecordKey::new().text(repository);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let known = snapshot.get(&TEAM_REPOSITORY_IDS, &key)?;
        let version = match known {
            Some(known) if known.value == id => return Ok((writes, ())),
            Some(known) => {
                let retired = format!("{repository}{RETIRED_REPOSITORY_SEPARATOR}{}", known.value);
                let bindings = snapshot.scan_prefix(&TEAM_DOCUMENT_BINDINGS, &RecordKey::new())?;
                if bindings.iter().any(|(_, owner)| owner.value == repository) {
                    stage_rebind(snapshot, &mut writes, repository, &retired)?;
                } else {
                    writes.delete_prefix(&TEAM_TRUSTED_DEVICES, &key)?;
                }
                writes.delete(&TEAM_SPACE_LINKS, &key)?;
                known.version
            }
            None => RecordVersion::ABSENT,
        };
        writes.put_if(&TEAM_REPOSITORY_IDS, &key, version, &id.to_owned())?;
        Ok((writes, ()))
    })
}

pub fn create_team_document(
    store: &SqlStore,
    document: &str,
    repository: &str,
    change_id: &str,
    change: &[u8],
) -> Result<()> {
    identifier(document)?;
    identifier(repository)?;
    identifier(change_id)?;
    let binding = RecordKey::new().text(document);
    store.durable().commit_optimistic(|snapshot| {
        if snapshot.get(&TEAM_DOCUMENT_BINDINGS, &binding)?.is_some()
            || !changes_in(snapshot, document)?.is_empty()
        {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentExists });
        }
        let mut writes = WriteSet::new();
        stage_change(
            snapshot,
            &mut writes,
            document,
            change_id,
            change,
            TeamLogHead(RecordVersion::ABSENT),
        )?;
        writes.put(&TEAM_DOCUMENT_BINDINGS, &binding, &repository.to_owned())?;
        Ok((writes, ()))
    })
}

pub fn merge_team_snapshot(
    store: &SqlStore,
    document: &str,
    mut merge: impl FnMut(&[Vec<u8>]) -> Result<Vec<u8>>,
) -> Result<()> {
    identifier(document)?;
    let snapshot_key = RecordKey::new().text(document).text(TEAM_SNAPSHOT_ID);
    store.durable().commit_optimistic(|snapshot| {
        let previous = snapshot.get(&TEAM_CHANGE_LOG, &snapshot_key)?;
        let expected = previous.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
        let merged = merge(&changes_in(snapshot, document)?)?;
        let mut writes = WriteSet::new();
        writes.put_if(&TEAM_CHANGE_LOG, &snapshot_key, expected, &merged)?;
        Ok((writes, ()))
    })
}

pub fn keep_team_document_copy(store: &SqlStore, copy: &[u8]) -> Result<PathBuf> {
    let failed = |detail: &str| store_failure("write", DOCUMENT_COPY_DIRECTORY, detail);
    let data = store.database_path().parent().ok_or_else(|| failed("store has no directory"))?;
    let directory = data.join(DOCUMENT_COPY_DIRECTORY);
    create_private_directory(&directory)?;
    let path = directory.join(format!("{:016x}.loro", fresh_team_document_peer()?));
    create_private_file(&path)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|mut file| file.write_all(copy).and_then(|()| file.sync_all()))
        .and_then(|()| std::fs::File::open(&directory)?.sync_all())
        .map_err(|error| failed(&error.to_string()))?;
    Ok(path)
}

pub fn replace_team_changes(
    store: &SqlStore,
    document: &str,
    expected: &[Vec<u8>],
    replacement: &[u8],
) -> Result<()> {
    identifier(document)?;
    let changes = RecordKey::new().text(document);
    let snapshot_key = changes.clone().text(TEAM_SNAPSHOT_ID);
    store.durable().commit_optimistic(|snapshot| {
        if changes_in(snapshot, document)? != expected {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::ChangeLogMoved });
        }
        let mut writes = WriteSet::new();
        for (key, record) in snapshot.scan_prefix(&TEAM_CHANGE_LOG, &changes)? {
            let id = change_id(&key)?;
            if id != TEAM_HEAD_ID && id != TEAM_SNAPSHOT_ID {
                writes.delete_if(&TEAM_CHANGE_LOG, &key, record.version)?;
            }
        }
        let version = snapshot.version(&TEAM_CHANGE_LOG, &snapshot_key)?;
        writes.put_if(&TEAM_CHANGE_LOG, &snapshot_key, version, &replacement.to_vec())?;
        let moved = TEAM_SNAPSHOT_ID.as_bytes().to_vec();
        let head = head_in(snapshot, document)?;
        writes.put_if(&TEAM_CHANGE_LOG, &head_key(document), head.0, &moved)?;
        Ok((writes, ()))
    })
}

pub fn migrate_team_document(
    store: &SqlStore,
    from: &str,
    to: &str,
    mut merge: impl FnMut(&[Vec<u8>], &[Vec<u8>]) -> Result<Vec<u8>>,
) -> Result<()> {
    identifier(from)?;
    identifier(to)?;
    let source = RecordKey::new().text(from);
    let target = RecordKey::new().text(to);
    let snapshot_key = target.clone().text(TEAM_SNAPSHOT_ID);
    store.durable().commit_optimistic(|snapshot| {
        let mut legacy = Vec::new();
        for (key, record) in snapshot.scan_prefix(&TEAM_CHANGE_LOG, &source)? {
            if change_id(&key)? != TEAM_HEAD_ID {
                legacy.push((key, record));
            }
        }
        let mut writes = WriteSet::new();
        if legacy.is_empty() {
            return Ok((writes, ()));
        }
        legacy.sort_by_key(|(_, record)| record.version);
        let expected = snapshot
            .get(&TEAM_CHANGE_LOG, &snapshot_key)?
            .map_or(RecordVersion::ABSENT, |record| record.version);
        let moved: Vec<Vec<u8>> = legacy.iter().map(|(_, record)| record.value.clone()).collect();
        let merged = merge(&moved, &changes_in(snapshot, to)?)?;
        writes.put_if(&TEAM_CHANGE_LOG, &snapshot_key, expected, &merged)?;
        for (key, record) in legacy.iter() {
            writes.delete_if(&TEAM_CHANGE_LOG, key, record.version)?;
        }
        Ok((writes, ()))
    })
}

fn change_id(key: &RecordKey) -> Result<String> {
    key.texts()?
        .into_iter()
        .nth(1)
        .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::Decode })
}

pub(super) fn changes_in(snapshot: &Snapshot, document: &str) -> Result<Vec<Vec<u8>>> {
    let mut records = Vec::new();
    for (key, record) in snapshot.scan_prefix(&TEAM_CHANGE_LOG, &RecordKey::new().text(document))? {
        if key.texts()?.get(1).map(String::as_str) != Some(TEAM_HEAD_ID) {
            records.push(record);
        }
    }
    records.sort_by_key(|record| record.version);
    Ok(records.into_iter().map(|record| record.value).collect())
}

pub(super) fn has_changes_in(snapshot: &Snapshot, document: &str) -> Result<bool> {
    for key in snapshot.keys_in_prefix(&TEAM_CHANGE_LOG, &RecordKey::new().text(document))? {
        if key.texts()?.get(1).map(String::as_str) != Some(TEAM_HEAD_ID) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn has_team_changes(store: &SqlStore, document: &str) -> Result<bool> {
    identifier(document)?;
    has_changes_in(&store.durable().snapshot()?, document)
}

pub fn list_team_changes(store: &SqlStore, document: &str) -> Result<Vec<Vec<u8>>> {
    identifier(document)?;
    changes_in(&store.durable().snapshot()?, document)
}

pub fn read_team_log(store: &SqlStore, document: &str) -> Result<TeamLogRead> {
    identifier(document)?;
    let snapshot = store.durable().snapshot()?;
    Ok(TeamLogRead {
        head: head_in(&snapshot, document)?,
        changes: changes_in(&snapshot, document)?,
    })
}

pub fn team_document_repository(store: &SqlStore, document: &str) -> Result<Option<String>> {
    identifier(document)?;
    Ok(store
        .durable()
        .snapshot()?
        .get(&TEAM_DOCUMENT_BINDINGS, &RecordKey::new().text(document))?
        .map(|record| record.value))
}
