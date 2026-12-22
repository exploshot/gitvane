use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::SpaceRole;

use super::team_docs::identifier;
use crate::engine::{
    RecordKey, Snapshot, TEAM_SPACE_DOCUMENTS, TEAM_SPACE_ENTRIES, TEAM_SPACE_LINKS, TEAM_SPACES,
    WriteSet,
};
use crate::error::store_failure;
use crate::sql::worker::SqlStore;

const MAX_PAGE_ROWS: usize = 500;
const MAX_ADMIN_CHANGES: usize = 128;
const MAX_DEVICE_CODE_BYTES: usize = 2048;
const MAX_EPOCH_RECORD_BYTES: usize = 64 * 1024;
const MAX_KNOWN_VERSION_BYTES: usize = 64 * 1024;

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
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceAdminWork {
    pub changes: Vec<StoredSpaceChange>,
    pub record: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredSpaceChange {
    Admit { device_code: String, seat: StoredSpaceSeat, pasted_at: SpaceHash },
    RemoveDevice(SpaceHash),
    RemoveMember([u8; 16]),
    Recovery(Option<(String, SpaceHash)>),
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
    pub after: u64,
    pub generation: u64,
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

fn within(length: usize, limit: usize) -> Result<()> {
    if length > limit {
        return Err(Error::RelaySpace { reason: RelaySpaceError::TooLarge });
    }
    Ok(())
}

fn check_admin_work(work: &StoredSpaceAdminWork) -> Result<()> {
    within(work.changes.len(), MAX_ADMIN_CHANGES)?;
    within(work.record.as_ref().map_or(0, Vec::len), MAX_EPOCH_RECORD_BYTES)?;
    for change in &work.changes {
        if let StoredSpaceChange::Admit { device_code, .. }
        | StoredSpaceChange::Recovery(Some((device_code, _))) = change
        {
            within(device_code.len(), MAX_DEVICE_CODE_BYTES)?;
        }
    }
    Ok(())
}

fn check_entry(entry: &StoredSpaceEntry) -> Result<()> {
    if let StoredSpaceEntryKind::Epoch { record } = &entry.kind {
        within(record.len(), MAX_EPOCH_RECORD_BYTES)?;
    }
    entry.document.as_deref().map_or(Ok(()), identifier)
}

fn rows_in(snapshot: &Snapshot, space: &SpaceKey) -> Result<Vec<(u64, StoredSpaceEntry)>> {
    snapshot
        .scan_prefix(&TEAM_SPACE_ENTRIES, &space_key(space))?
        .into_iter()
        .map(|(key, record)| {
            let seq = key.trailing_u64().ok_or_else(|| corrupt_key(TEAM_SPACE_ENTRIES.name()))?;
            Ok((seq, record.value))
        })
        .collect()
}

fn progress(state: StoredSpaceEntryState) -> Option<(bool, u8)> {
    match state {
        StoredSpaceEntryState::Merged | StoredSpaceEntryState::Rejected(_) => Some((true, 0)),
        StoredSpaceEntryState::Attempting(attempts) => Some((false, attempts)),
        StoredSpaceEntryState::Pending(_) | StoredSpaceEntryState::NotLinked => None,
    }
}

fn progress_by_hash(
    rows: &[(u64, StoredSpaceEntry)],
) -> BTreeMap<SpaceHash, StoredSpaceEntryState> {
    let mut states: Vec<_> = rows
        .iter()
        .filter_map(|(_, row)| progress(row.state).map(|rank| (rank, row.hash, row.state)))
        .collect();
    states.sort_by_key(|(rank, ..)| *rank);
    states.into_iter().map(|(_, hash, state)| (hash, state)).collect()
}

fn require_epoch_kept(
    rows: &[(u64, StoredSpaceEntry)],
    seq: u64,
    entry: &StoredSpaceEntry,
) -> Result<()> {
    let lost = rows.iter().any(|(held, row)| {
        *held == seq
            && matches!(row.kind, StoredSpaceEntryKind::Epoch { .. })
            && (row.hash != entry.hash || row.kind != entry.kind)
    });
    if lost {
        return Err(store_failure(
            "put",
            TEAM_SPACE_ENTRIES.name(),
            "epoch record row must be removed first",
        ));
    }
    Ok(())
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
    let next = change(previous)?;
    next.space.admin_work.as_ref().map_or(Ok(()), check_admin_work)?;
    writes.put_if(&TEAM_SPACES, &key, version, &next)
}

pub fn put_space(store: &SqlStore, space: &SpaceKey, value: &StoredSpace) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let (cursor, generation) =
                previous.map_or((0, 0), |record| (record.cursor, record.generation));
            Ok(StoredSpaceRecord { space: value.clone(), cursor, generation })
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
    within(page.entries.len(), MAX_PAGE_ROWS)?;
    within(page.known_versions.len(), MAX_PAGE_ROWS)?;
    for (_, entry) in &page.entries {
        check_entry(entry)?;
    }
    for (_, version) in &page.known_versions {
        within(version.len(), MAX_KNOWN_VERSION_BYTES)?;
    }
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let mut record = previous.ok_or_else(missing_space)?;
            if page.generation != record.generation {
                return Err(Error::StoreWriteConflict {
                    keyspace: TEAM_SPACES.name(),
                    expected: page.generation,
                    found: record.generation,
                });
            }
            let last = page
                .entries
                .iter()
                .try_fold(page.after, |last, &(seq, _)| (seq > last).then_some(seq))
                .filter(|_| page.after <= record.cursor)
                .ok_or_else(|| {
                    store_failure("put", TEAM_SPACES.name(), "page does not follow the cursor")
                })?;
            if !page.entries.is_empty() {
                record.cursor = record.cursor.max(last);
            }
            Ok(record)
        })?;
        let rows = rows_in(snapshot, space)?;
        let known = progress_by_hash(&rows);
        for (seq, entry) in &page.entries {
            require_epoch_kept(&rows, *seq, entry)?;
            let state = match known.get(&entry.hash) {
                Some(&settled) if progress(settled) == Some((true, 0)) => settled,
                _ => entry.state,
            };
            let row = StoredSpaceEntry { state, ..entry.clone() };
            writes.put(&TEAM_SPACE_ENTRIES, &entry_key(space, *seq), &row)?;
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
) -> Result<StoredSpaceEntryState> {
    check_entry(entry)?;
    let key = entry_key(space, seq);
    store.durable().commit_optimistic(|snapshot| {
        let version = snapshot.version(&TEAM_SPACE_ENTRIES, &key)?;
        let rows = rows_in(snapshot, space)?;
        let mut writes = WriteSet::new();
        let state = match progress_by_hash(&rows).get(&entry.hash) {
            Some(&StoredSpaceEntryState::Attempting(attempts)) => {
                StoredSpaceEntryState::Attempting(attempts.saturating_add(1))
            }
            Some(&settled) => return Ok((writes, settled)),
            None => StoredSpaceEntryState::Attempting(1),
        };
        stage_space(snapshot, &mut writes, space, |previous| previous.ok_or_else(missing_space))?;
        require_epoch_kept(&rows, seq, entry)?;
        let row = StoredSpaceEntry { state, ..entry.clone() };
        writes.put_if(&TEAM_SPACE_ENTRIES, &key, version, &row)?;
        Ok((writes, state))
    })
}

pub fn list_space_entries(
    store: &SqlStore,
    space: &SpaceKey,
) -> Result<Vec<(u64, StoredSpaceEntry)>> {
    rows_in(&store.durable().snapshot()?, space)
}

pub fn remove_space_entry(
    store: &SqlStore,
    space: &SpaceKey,
    seq: u64,
    expected: &SpaceHash,
) -> Result<bool> {
    let key = entry_key(space, seq);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let held = snapshot
            .get(&TEAM_SPACE_ENTRIES, &key)?
            .filter(|record| record.value.hash == *expected);
        let removed = held.is_some();
        if let Some(record) = held {
            writes.delete_if(&TEAM_SPACE_ENTRIES, &key, record.version)?;
        }
        Ok((writes, removed))
    })
}

pub fn rewind_space_cursor(store: &SqlStore, space: &SpaceKey) -> Result<()> {
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let record = previous.ok_or_else(missing_space)?;
            let generation = record.generation.checked_add(1).ok_or_else(|| {
                store_failure("put", TEAM_SPACES.name(), "rewind generation exhausted")
            })?;
            Ok(StoredSpaceRecord { cursor: 0, generation, ..record })
        })?;
        writes.delete_prefix(&TEAM_SPACE_DOCUMENTS, &space_key(space))?;
        Ok((writes, ()))
    })
}

pub fn remove_space(store: &SqlStore, space: &SpaceKey) -> Result<()> {
    let key = space_key(space);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if let Some(record) = snapshot.get(&TEAM_SPACES, &key)? {
            writes.delete_if(&TEAM_SPACES, &key, record.version)?;
        }
        writes.delete_prefix(&TEAM_SPACE_ENTRIES, &key)?;
        writes.delete_prefix(&TEAM_SPACE_DOCUMENTS, &key)?;
        for (repository, link) in snapshot.scan_prefix(&TEAM_SPACE_LINKS, &RecordKey::new())? {
            if link.value.space == *space {
                writes.delete_if(&TEAM_SPACE_LINKS, &repository, link.version)?;
            }
        }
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
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, &link.space, |previous| {
            previous.ok_or_else(missing_space)
        })?;
        writes.put(&TEAM_SPACE_LINKS, &RecordKey::new().text(repository), link)?;
        Ok((writes, ()))
    })
}

pub fn unlink_space_repository(store: &SqlStore, repository: &str) -> Result<bool> {
    identifier(repository)?;
    let key = RecordKey::new().text(repository);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let held = snapshot.get(&TEAM_SPACE_LINKS, &key)?;
        let removed = held.is_some();
        if let Some(record) = held {
            writes.delete_if(&TEAM_SPACE_LINKS, &key, record.version)?;
        }
        Ok((writes, removed))
    })
}

pub fn list_space_links(store: &SqlStore) -> Result<Vec<(String, StoredSpaceLink)>> {
    store
        .durable()
        .scan(&TEAM_SPACE_LINKS)?
        .into_iter()
        .map(|(key, record)| Ok((key.single_text()?, record.value)))
        .collect()
}
