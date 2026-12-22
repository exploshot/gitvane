use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::{OperationSpan, SpaceRole};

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
pub const MAX_EPOCH_RECORD_BYTES: usize = 64 * 1024;
pub const MAX_ENTRY_SPANS: usize = 64 * 1024;
const REWIND_STEP: u64 = 1 << 32;
pub const MAX_UNANSWERED_CUTS: usize = 128;

pub type SpaceKey = [u8; 16];
pub type SpaceHash = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpace {
    pub genesis: SpaceHash,
    pub head: SpaceHash,
    pub seen: SpaceHash,
    pub role: SpaceRole,
    pub admin_work: Option<StoredSpaceAdminWork>,
    pub unanswered_cuts: Vec<StoredSpaceChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceRecord {
    pub space: StoredSpace,
    pub cursor: u64,
    pub generation: u64,
}

impl StoredSpaceRecord {
    pub fn adoption(&self) -> u64 {
        self.generation % REWIND_STEP
    }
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
    pub spans: Vec<OperationSpan>,
    pub seen_at: i64,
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
    ForeignBranch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceLink {
    pub root: String,
    pub space: SpaceKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRecord {
    link: StoredSpaceLink,
    state: LinkState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum LinkState {
    Active,
    Ended,
    GitPublishingAllowed,
    ActiveWithProgrammes,
    ActiveProgrammesDeclined,
}

impl LinkRecord {
    fn is_active(&self) -> bool {
        matches!(
            self.state,
            LinkState::Active
                | LinkState::ActiveWithProgrammes
                | LinkState::ActiveProgrammesDeclined
        )
    }

    fn active(self) -> Option<StoredSpaceLink> {
        self.is_active().then_some(self.link)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpaceDocument {
    pub name: String,
    pub root: String,
    pub scope: String,
}

#[derive(Debug, Default)]
pub struct SpaceLogPage {
    pub after: u64,
    pub generation: u64,
    pub entries: Vec<(u64, StoredSpaceEntry)>,
    pub documents: Vec<StoredSpaceDocument>,
    pub head: Option<(SpaceHash, SpaceRole)>,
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
    within(entry.spans.len(), MAX_ENTRY_SPANS)?;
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

type Rank = (u8, u8);

const SETTLED: Rank = (1, 0);

fn rank(state: StoredSpaceEntryState) -> Option<Rank> {
    match state {
        StoredSpaceEntryState::Rejected(
            SpaceRejection::UnknownAuthor | SpaceRejection::NotAdmin,
        )
        | StoredSpaceEntryState::Pending(_)
        | StoredSpaceEntryState::NotLinked => None,
        StoredSpaceEntryState::Attempting(attempts) => Some((0, attempts)),
        StoredSpaceEntryState::Rejected(_) => Some(SETTLED),
        StoredSpaceEntryState::Merged => Some((2, 0)),
    }
}

fn has_content(row: &StoredSpaceEntry) -> bool {
    !row.spans.is_empty()
        || matches!(&row.kind, StoredSpaceEntryKind::Epoch { record } if !record.is_empty())
}

fn without_content(row: StoredSpaceEntry) -> StoredSpaceEntry {
    let kind = match row.kind {
        StoredSpaceEntryKind::Epoch { .. } => StoredSpaceEntryKind::Epoch { record: Vec::new() },
        kind => kind,
    };
    StoredSpaceEntry { kind, spans: Vec::new(), ..row }
}

fn best_by_hash(rows: &[(u64, StoredSpaceEntry)]) -> BTreeMap<SpaceHash, &StoredSpaceEntry> {
    let mut best: Vec<&StoredSpaceEntry> = rows.iter().map(|(_, row)| row).collect();
    best.sort_by_key(|row| (rank(row.state), has_content(row)));
    best.into_iter().map(|row| (row.hash, row)).collect()
}

fn require_epoch_kept(
    rows: &[(u64, StoredSpaceEntry)],
    seq: u64,
    entry: &StoredSpaceEntry,
) -> Result<()> {
    let lost = rows.iter().any(|(held, row)| {
        *held == seq
            && matches!(&row.kind, StoredSpaceEntryKind::Epoch { record } if !record.is_empty())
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
    within(next.space.unanswered_cuts.len(), MAX_UNANSWERED_CUTS)?;
    writes.put_if(&TEAM_SPACES, &key, version, &next)
}

fn next_generation(generation: u64) -> Result<u64> {
    raised(generation, 1)
}

fn raised(generation: u64, step: u64) -> Result<u64> {
    generation
        .checked_add(step)
        .ok_or_else(|| store_failure("put", TEAM_SPACES.name(), "rewind generation exhausted"))
}

fn open_removal(
    work: StoredSpaceAdminWork,
    records: &[(u64, StoredSpaceEntry)],
) -> Option<StoredSpaceAdminWork> {
    let removes = work.changes.iter().any(|change| {
        matches!(change, StoredSpaceChange::RemoveDevice(_) | StoredSpaceChange::RemoveMember(_))
    });
    let logged = |bytes: &Vec<u8>| {
        records.iter().any(|(_, row)| match &row.kind {
            StoredSpaceEntryKind::Epoch { record } => record == bytes,
            _ => false,
        })
    };
    let record = work.record.filter(logged);
    removes.then_some(StoredSpaceAdminWork { record, ..work })
}

pub fn adopt_space(
    store: &SqlStore,
    space: &SpaceKey,
    value: &StoredSpace,
    records: &[(u64, StoredSpaceEntry)],
) -> Result<()> {
    for (_, record) in records {
        check_entry(record)?;
    }
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let mut space = value.clone();
            let generation = match previous {
                Some(held) => {
                    if held.space.genesis == space.genesis {
                        let removal =
                            held.space.admin_work.and_then(|work| open_removal(work, records));
                        space.admin_work = space.admin_work.or(removal);
                        space.unanswered_cuts = held.space.unanswered_cuts;
                    }
                    next_generation(held.generation)?
                }
                None => 0,
            };
            Ok(StoredSpaceRecord { space, cursor: 0, generation })
        })?;
        writes.delete_prefix(&TEAM_SPACE_ENTRIES, &space_key(space))?;
        for (seq, record) in records {
            writes.put(&TEAM_SPACE_ENTRIES, &entry_key(space, *seq), record)?;
        }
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
    within(page.documents.len(), MAX_PAGE_ROWS)?;
    for (_, entry) in &page.entries {
        check_entry(entry)?;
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
            if let Some((head, role)) = page.head {
                record.space.head = head;
                record.space.role = role;
            }
            Ok(record)
        })?;
        let rows = rows_in(snapshot, space)?;
        let known = best_by_hash(&rows);
        let mut kept: BTreeMap<SpaceHash, u64> = rows
            .iter()
            .filter(|(_, row)| has_content(row))
            .map(|(seq, row)| (row.hash, *seq))
            .collect();
        for (seq, entry) in &page.entries {
            let settled = known.get(&entry.hash).copied().filter(|held| {
                rank(held.state) >= Some(SETTLED) && rank(held.state) >= rank(entry.state)
            });
            let mut row = match settled {
                Some(held) => held.clone(),
                None => entry.clone(),
            };
            if row.state != StoredSpaceEntryState::Merged
                || *kept.entry(entry.hash).or_insert(*seq) != *seq
            {
                row = without_content(row);
            }
            require_epoch_kept(&rows, *seq, &row)?;
            writes.put(&TEAM_SPACE_ENTRIES, &entry_key(space, *seq), &row)?;
        }
        for document in &page.documents {
            writes.put(&TEAM_SPACE_DOCUMENTS, &document_key(space, &document.name)?, document)?;
        }
        Ok((writes, ()))
    })
}

pub fn list_space_entries(
    store: &SqlStore,
    space: &SpaceKey,
) -> Result<Vec<(u64, StoredSpaceEntry)>> {
    rows_in(&store.durable().snapshot()?, space)
}

pub fn rewind_space_cursor(
    store: &SqlStore,
    space: &SpaceKey,
    log: &[(u64, SpaceHash)],
) -> Result<()> {
    let listed: BTreeSet<SpaceHash> = log.iter().map(|(_, hash)| *hash).collect();
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, space, |previous| {
            let record = previous.ok_or_else(missing_space)?;
            let generation = raised(record.generation, REWIND_STEP)?;
            Ok(StoredSpaceRecord { cursor: 0, generation, ..record })
        })?;
        let rows = rows_in(snapshot, space)?;
        let lost = rows.iter().any(|(_, row)| {
            matches!(row.kind, StoredSpaceEntryKind::Epoch { .. })
                && row.state == StoredSpaceEntryState::Merged
                && !listed.contains(&row.hash)
        });
        if lost {
            return Err(store_failure(
                "put",
                TEAM_SPACES.name(),
                "accepted epoch record is missing from the log",
            ));
        }
        let held = best_by_hash(&rows);
        let mut placed = BTreeSet::new();
        writes.delete_prefix(&TEAM_SPACE_ENTRIES, &space_key(space))?;
        for (seq, hash) in log {
            if let Some(row) = held.get(hash) {
                let row = StoredSpaceEntry::clone(row);
                let row = if placed.insert(*hash) { row } else { without_content(row) };
                writes.put(&TEAM_SPACE_ENTRIES, &entry_key(space, *seq), &row)?;
            }
        }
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
        for (repository, held) in snapshot.scan_prefix(&TEAM_SPACE_LINKS, &RecordKey::new())? {
            if held.value.is_active() && held.value.link.space == *space {
                let ended = LinkRecord { state: LinkState::Ended, ..held.value };
                writes.put_if(&TEAM_SPACE_LINKS, &repository, held.version, &ended)?;
            }
        }
        Ok((writes, ()))
    })
}

pub fn list_space_documents(
    store: &SqlStore,
    space: &SpaceKey,
) -> Result<Vec<StoredSpaceDocument>> {
    Ok(store
        .durable()
        .snapshot()?
        .scan_prefix(&TEAM_SPACE_DOCUMENTS, &space_key(space))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect())
}

pub fn register_linked_document(
    store: &SqlStore,
    repository: &str,
    document: &StoredSpaceDocument,
) -> Result<()> {
    identifier(repository)?;
    let repository = RecordKey::new().text(repository);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let link = snapshot
            .get(&TEAM_SPACE_LINKS, &repository)?
            .and_then(|held| held.value.active())
            .filter(|link| link.root == document.root);
        if let Some(link) = link {
            let key = document_key(&link.space, &document.name)?;
            let held = snapshot.get(&TEAM_SPACE_DOCUMENTS, &key)?;
            if held.is_none_or(|held| held.value != *document) {
                writes.put(&TEAM_SPACE_DOCUMENTS, &key, document)?;
            }
        }
        Ok((writes, ()))
    })
}

pub fn link_space_repository(
    store: &SqlStore,
    repository: &str,
    link: &StoredSpaceLink,
    moves_from: Option<&SpaceKey>,
) -> Result<()> {
    identifier(repository)?;
    identifier(&link.root)?;
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_space(snapshot, &mut writes, &link.space, |previous| {
            previous.ok_or_else(missing_space)
        })?;
        let key = RecordKey::new().text(repository);
        let version = snapshot.version(&TEAM_SPACE_LINKS, &key)?;
        if let Some(held) = snapshot.get(&TEAM_SPACE_LINKS, &key)?.map(|held| held.value) {
            let space = held.link.space;
            if space != link.space && (held.is_active() || moves_from != Some(&space)) {
                return Err(Error::RelaySpace {
                    reason: RelaySpaceError::LinkedElsewhere { space },
                });
            }
        }
        let next = LinkRecord { link: link.clone(), state: LinkState::ActiveWithProgrammes };
        writes.put_if(&TEAM_SPACE_LINKS, &key, version, &next)?;
        Ok((writes, ()))
    })
}

pub(super) fn stage_link_retirement(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    repository: &str,
    retired: &str,
) -> Result<()> {
    let key = RecordKey::new().text(repository);
    if let Some(held) = snapshot.get(&TEAM_SPACE_LINKS, &key)? {
        writes.delete_if(&TEAM_SPACE_LINKS, &key, held.version)?;
        writes.put(&TEAM_SPACE_LINKS, &RecordKey::new().text(retired), &held.value)?;
    }
    Ok(())
}

pub fn get_space_link(store: &SqlStore, repository: &str) -> Result<Option<StoredSpaceLink>> {
    identifier(repository)?;
    Ok(store
        .durable()
        .get(&TEAM_SPACE_LINKS, &RecordKey::new().text(repository))?
        .and_then(|record| record.value.active()))
}

pub fn unlink_space_repository(store: &SqlStore, repository: &str) -> Result<bool> {
    identifier(repository)?;
    let key = RecordKey::new().text(repository);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        let held = snapshot.get(&TEAM_SPACE_LINKS, &key)?.filter(|held| held.value.is_active());
        let removed = held.is_some();
        if let Some(held) = held {
            let ended = LinkRecord { state: LinkState::Ended, ..held.value };
            writes.put_if(&TEAM_SPACE_LINKS, &key, held.version, &ended)?;
        }
        Ok((writes, removed))
    })
}

pub fn git_publishing_refusal(
    store: &SqlStore,
    repository: &str,
) -> Result<Option<RelaySpaceError>> {
    identifier(repository)?;
    let held = store.durable().get(&TEAM_SPACE_LINKS, &RecordKey::new().text(repository))?;
    Ok(held.and_then(|held| match held.value.state {
        LinkState::Active
        | LinkState::ActiveWithProgrammes
        | LinkState::ActiveProgrammesDeclined => Some(RelaySpaceError::LinkedToSpace),
        LinkState::Ended => Some(RelaySpaceError::UnlinkedFromSpace),
        LinkState::GitPublishingAllowed => None,
    }))
}

pub fn allow_git_publishing(store: &SqlStore, repository: &str) -> Result<()> {
    identifier(repository)?;
    let key = RecordKey::new().text(repository);
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if let Some(held) = snapshot.get(&TEAM_SPACE_LINKS, &key)? {
            if held.value.is_active() {
                return Err(Error::RelaySpace { reason: RelaySpaceError::LinkedToSpace });
            }
            let allowed = LinkRecord { state: LinkState::GitPublishingAllowed, ..held.value };
            writes.put_if(&TEAM_SPACE_LINKS, &key, held.version, &allowed)?;
        }
        Ok((writes, ()))
    })
}

pub fn answer_programme_question(store: &SqlStore, space: &SpaceKey, shared: bool) -> Result<()> {
    share_programmes(store, shared, |_, held| {
        held.state == LinkState::Active && held.link.space == *space
    })
}

pub fn share_repository_programmes(store: &SqlStore, repository: &str, shared: bool) -> Result<()> {
    identifier(repository)?;
    let key = RecordKey::new().text(repository);
    share_programmes(store, shared, |linked, held| *linked == key && held.is_active())
}

fn share_programmes(
    store: &SqlStore,
    shared: bool,
    concerns: impl Fn(&RecordKey, &LinkRecord) -> bool,
) -> Result<()> {
    let state =
        if shared { LinkState::ActiveWithProgrammes } else { LinkState::ActiveProgrammesDeclined };
    store.durable().commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        for (repository, held) in snapshot.scan_prefix(&TEAM_SPACE_LINKS, &RecordKey::new())? {
            if concerns(&repository, &held.value) {
                let answered = LinkRecord { state, ..held.value };
                writes.put_if(&TEAM_SPACE_LINKS, &repository, held.version, &answered)?;
            }
        }
        Ok((writes, ()))
    })
}

pub fn programmes_undecided(store: &SqlStore, space: &SpaceKey) -> Result<bool> {
    let undecided = links_where(store, |held| held.state == LinkState::Active)?;
    Ok(undecided.iter().any(|(_, link)| link.space == *space))
}

pub fn list_space_links(store: &SqlStore) -> Result<Vec<(String, StoredSpaceLink)>> {
    links_where(store, LinkRecord::is_active)
}

pub fn list_programme_links(store: &SqlStore) -> Result<Vec<(String, StoredSpaceLink)>> {
    links_where(store, |held| held.state == LinkState::ActiveWithProgrammes)
}

fn links_where(
    store: &SqlStore,
    wanted: impl Fn(&LinkRecord) -> bool,
) -> Result<Vec<(String, StoredSpaceLink)>> {
    store
        .durable()
        .scan(&TEAM_SPACE_LINKS)?
        .into_iter()
        .filter(|(_, record)| wanted(&record.value))
        .map(|(key, record)| (key, record.value.link))
        .map(|(key, link)| Ok((key.single_text()?, link)))
        .collect()
}
