use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::SpaceRole;

use super::team_docs::identifier;
use crate::engine::{
    RecordKey, Snapshot, TEAM_SPACE_DOCUMENTS, TEAM_SPACE_ENTRIES, TEAM_SPACE_LINKS, TEAM_SPACES,
    WriteSet,
};
use crate::error::store_failure;
use crate::sql::worker::SqlStore;

pub type SpaceKey = [u8; 16];
pub type SpaceHash = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpace {
    pub genesis: SpaceHash,
    pub head: SpaceHash,
    pub role: SpaceRole,
    pub admin_work: Option<StoredSpaceAdminWork>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceRecord {
    pub space: StoredSpace,
    pub cursor: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceAdminWork {
    pub changes: Vec<StoredSpaceChange>,
    pub record: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredSpaceChange {
    Admit { device_code: String, seat: StoredSpaceSeat },
    RemoveDevice(SpaceHash),
    RemoveMember([u8; 16]),
    Recovery { device_code: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredSpaceSeat {
    Owner,
    NewMember,
    SameMemberAs(SpaceHash),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceEntry {
    pub hash: SpaceHash,
    pub size: u64,
    pub kind: StoredSpaceEntryKind,
    pub document: Option<String>,
    pub author: SpaceHash,
    pub state: StoredSpaceEntryState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredSpaceEntryKind {
    Difference,
    FullExport,
    Epoch { record: Vec<u8> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredSpaceEntryState {
    Merged,
    Pending(SpacePendingReason),
    NotLinked,
    Attempting(u8),
    Rejected(SpaceRejection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpacePendingReason {
    Gap,
    UnknownEpoch,
    UnsupportedVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpaceRejection {
    Malformed,
    Unauthentic,
    UnknownAuthor,
    NotAdmin,
    WrongSpace,
    TooLarge,
    PersonalDocument,
    SnapshotRefused,
    ReusedOperation,
    Undecodable,
    Crashed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceLink {
    pub root: String,
    pub space: SpaceKey,
}

#[derive(Debug, Default)]
pub struct SpaceLogPage {
    pub entries: Vec<(u64, StoredSpaceEntry)>,
    pub known_versions: Vec<(String, Vec<u8>)>,
}

fn space_key(space: &SpaceKey) -> RecordKey {
    RecordKey::new().fixed(space)
}

fn entry_key(space: &SpaceKey, seq: u64) -> RecordKey {
    space_key(space).u64(seq)
}

fn document_key(space: &SpaceKey, document: &str) -> Result<RecordKey> {
    identifier(document)?;
    Ok(space_key(space).text(document))
}

fn missing_space() -> Error {
    store_failure("get", TEAM_SPACES.name(), "space is not stored")
}

fn corrupt_key(keyspace: &str) -> Error {
    store_failure("decode", keyspace, "space key is malformed")
}

fn stage_space(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    space: &SpaceKey,
    change: impl FnOnce(Option<StoredSpaceRecord>) -> Result<StoredSpaceRecord>,
) -> Result<()> {
    let key = space_key(space);
    let version = snapshot.version(&TEAM_SPACES, &key)?;
    let previous = snapshot.get(&TEAM_SPACES, &key)?.map(|record| record.value);
    writes.put_if(&TEAM_SPACES, &key, version, &change(previous)?)
}

pub fn put_space(store: &SqlStore, space: &SpaceKey, value: &StoredSpace) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let cursor = previous.map_or(0, |record| record.cursor);
            Ok(StoredSpaceRecord { space: value.clone(), cursor })
        })?;
        Ok((writes, ()))
    })
}

pub fn update_space(
    store: &SqlStore,
    space: &SpaceKey,
    mut change: impl FnMut(&mut StoredSpace),
) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let mut record = previous.ok_or_else(missing_space)?;
            change(&mut record.space);
            Ok(record)
        })?;
        Ok((writes, ()))
    })
}

pub fn get_space(store: &SqlStore, space: &SpaceKey) -> Result<Option<StoredSpaceRecord>> {
    Ok(store.durable().get(&TEAM_SPACES, &space_key(space))?.map(|record| record.value))
}

pub fn list_spaces(store: &SqlStore) -> Result<Vec<(SpaceKey, StoredSpaceRecord)>> {
    store
        .durable()
        .scan(&TEAM_SPACES)?
        .into_iter()
        .map(|(key, record)| {
            let space = key.as_bytes().try_into().map_err(|_| corrupt_key(TEAM_SPACES.name()))?;
            Ok((space, record.value))
        })
        .collect()
}

pub fn commit_space_page(store: &SqlStore, space: &SpaceKey, page: &SpaceLogPage) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let mut record = previous.ok_or_else(missing_space)?;
            record.cursor = page.entries.iter().map(|(seq, _)| *seq).fold(record.cursor, u64::max);
            Ok(record)
        })?;
        for (seq, entry) in &page.entries {
            writes.put(&TEAM_SPACE_ENTRIES, &entry_key(space, *seq), entry)?;
        }
        for (document, version) in &page.known_versions {
            writes.put(&TEAM_SPACE_DOCUMENTS, &document_key(space, document)?, version)?;
        }
        Ok((writes, ()))
    })
}

pub fn begin_space_entry_attempt(
    store: &SqlStore,
    space: &SpaceKey,
    seq: u64,
    entry: &StoredSpaceEntry,
) -> Result<u8> {
    let key = entry_key(space, seq);
    store.durable().commit_optimistic(|snapshot| {
        snapshot.get(&TEAM_SPACES, &space_key(space))?.ok_or_else(missing_space)?;
        let version = snapshot.version(&TEAM_SPACE_ENTRIES, &key)?;
        let attempts = match snapshot.get(&TEAM_SPACE_ENTRIES, &key)?.map(|record| record.value) {
            Some(StoredSpaceEntry {
                hash,
                state: StoredSpaceEntryState::Attempting(attempts),
                ..
            }) if hash == entry.hash => attempts.saturating_add(1),
            _ => 1,
        };
        let row = StoredSpaceEntry {
            state: StoredSpaceEntryState::Attempting(attempts),
            ..entry.clone()
        };
        let mut writes = WriteSet::new();
        writes.put_if(&TEAM_SPACE_ENTRIES, &key, version, &row)?;
        Ok((writes, attempts))
    })
}

pub fn list_space_entries(
    store: &SqlStore,
    space: &SpaceKey,
) -> Result<Vec<(u64, StoredSpaceEntry)>> {
    store
        .durable()
        .snapshot()?
        .scan_prefix(&TEAM_SPACE_ENTRIES, &space_key(space))?
        .into_iter()
        .map(|(key, record)| {
            let seq = key.trailing_u64().ok_or_else(|| corrupt_key(TEAM_SPACE_ENTRIES.name()))?;
            Ok((seq, record.value))
        })
        .collect()
}

pub fn remove_space_entry(store: &SqlStore, space: &SpaceKey, seq: u64) -> Result<()> {
    let mut writes = WriteSet::new();
    writes.delete(&TEAM_SPACE_ENTRIES, &entry_key(space, seq))?;
    store.durable().commit(writes)
}

pub fn rewind_space_cursor(store: &SqlStore, space: &SpaceKey) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let record = previous.ok_or_else(missing_space)?;
            Ok(StoredSpaceRecord { cursor: 0, ..record })
        })?;
        writes.delete_prefix(&TEAM_SPACE_DOCUMENTS, &space_key(space))?;
        Ok((writes, ()))
    })
}

pub fn space_document_version(
    store: &SqlStore,
    space: &SpaceKey,
    document: &str,
) -> Result<Option<Vec<u8>>> {
    Ok(store
        .durable()
        .get(&TEAM_SPACE_DOCUMENTS, &document_key(space, document)?)?
        .map(|record| record.value))
}

pub fn link_space_repository(
    store: &SqlStore,
    repository: &str,
    link: &StoredSpaceLink,
) -> Result<()> {
    identifier(repository)?;
    identifier(&link.root)?;
    store.durable().put(&TEAM_SPACE_LINKS, &RecordKey::new().text(repository), link)
}

pub fn list_space_links(store: &SqlStore) -> Result<Vec<(String, StoredSpaceLink)>> {
    store
        .durable()
        .scan(&TEAM_SPACE_LINKS)?
        .into_iter()
        .map(|(key, record)| Ok((key.single_text()?, record.value)))
        .collect()
}
