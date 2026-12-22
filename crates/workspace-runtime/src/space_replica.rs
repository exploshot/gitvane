use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use shared_errors::{Error, RelaySpaceError, Result, TeamDocumentRejection};
use shared_types::{OperationSpan, QuotaClaim, SpaceDevice, SpaceRole, SpaceStatus};
use store::{
    ForeignOwner, SpaceHash, SpaceLogPage, SpacePendingReason, SpaceRejection, SqlStore,
    StoredSpaceDocument, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState,
};
use team_docs::{
    Acceptance, DeviceId, DocumentIdentity, EntryHeader, RecordId, SpaceEntry, SpaceId,
    SpaceIdentity, SpaceKeys, TeamDocumentKind, UpdateForm, UpdateOrigin, VerifiedUpdate,
};

use crate::blocking::run_blocking;
use crate::local_review_quality::timestamp;
use crate::team_document_access::require_claimable_document;
use crate::team_document_sync::{NamedReplica, fold_local_store};

const OPERATION: &str = "space_sync";
const MAX_CRASHED_ATTEMPTS: u8 = 2;
const OVERDUE_SECONDS: i64 = 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedRecord {
    pub signer: DeviceId,
    pub signed_by_recovery: bool,
    pub recovery_changed: bool,
    pub removed_devices: Vec<SpaceDevice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullOutcome {
    pub merged: usize,
    pub rewound: bool,
    pub accepted_records: Vec<AcceptedRecord>,
    pub foreign_records: Vec<DeviceId>,
    pub reused_operations: Vec<(String, DeviceId)>,
    pub overdue_records: usize,
    pub overdue_gaps: usize,
}

pub(crate) struct Arrival {
    pub(crate) seq: u64,
    pub(crate) hash: SpaceHash,
    pub(crate) bytes: Option<Vec<u8>>,
}

pub(crate) enum Outgoing {
    Held,
    Entries { sealed: Vec<Vec<u8>>, claim: QuotaClaim },
}

#[derive(Default)]
struct Moved {
    connected: bool,
    head: bool,
    documents: BTreeSet<String>,
}

struct Candidate {
    seq: u64,
    row: StoredSpaceEntry,
    update: VerifiedUpdate,
}

pub struct SpaceReplica {
    space: SpaceId,
    open: Option<OpenSpace>,
}

impl SpaceReplica {
    pub async fn open(
        store: Arc<SqlStore>,
        identity: Arc<SpaceIdentity>,
        space: SpaceId,
    ) -> Result<Self> {
        let open = run_blocking(OPERATION, move || OpenSpace::load(store, identity, space)).await?;
        Ok(Self { space, open: Some(open) })
    }

    pub fn space(&self) -> SpaceId {
        self.space
    }

    pub fn status(&self) -> Result<SpaceStatus> {
        self.open
            .as_ref()
            .map(|open| open.keys.status())
            .ok_or_else(|| refuse(RelaySpaceError::Interrupted))
    }

    pub(crate) async fn run<T, F>(&mut self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut OpenSpace) -> Result<T> + Send + 'static,
    {
        let mut open = self.open.take().ok_or_else(|| refuse(RelaySpaceError::Interrupted))?;
        let (open, value) = run_blocking(OPERATION, move || {
            let value = work(&mut open)?;
            Ok((open, value))
        })
        .await?;
        self.open = Some(open);
        Ok(value)
    }
}

fn refuse(reason: RelaySpaceError) -> Error {
    Error::RelaySpace { reason }
}

fn refused_state(error: Error) -> Result<StoredSpaceEntryState> {
    use StoredSpaceEntryState::{Pending, Rejected};
    Ok(match error {
        Error::RelaySpace { reason } => match reason {
            RelaySpaceError::DeviceRemoved
            | RelaySpaceError::SlotRefused
            | RelaySpaceError::CryptoFailed
            | RelaySpaceError::RandomUnavailable => return Err(refuse(reason)),
            RelaySpaceError::UnknownEpoch | RelaySpaceError::BrokenChain => {
                Pending(SpacePendingReason::UnknownEpoch)
            }
            RelaySpaceError::UnsupportedVersion => Pending(SpacePendingReason::UnsupportedVersion),
            RelaySpaceError::UnknownAuthor => Rejected(SpaceRejection::UnknownAuthor),
            RelaySpaceError::NotAdmin => Rejected(SpaceRejection::NotAdmin),
            RelaySpaceError::WrongSpace => Rejected(SpaceRejection::WrongSpace),
            RelaySpaceError::TooLarge => Rejected(SpaceRejection::TooLarge),
            RelaySpaceError::PersonalDocument => Rejected(SpaceRejection::PersonalDocument),
            RelaySpaceError::SnapshotRefused => Rejected(SpaceRejection::SnapshotRefused),
            RelaySpaceError::Unauthentic => Rejected(SpaceRejection::Unauthentic),
            RelaySpaceError::ForeignBranch => Rejected(SpaceRejection::ForeignBranch),
            RelaySpaceError::ReusedOperation { .. } => Rejected(SpaceRejection::ReusedOperation),
            _ => Rejected(SpaceRejection::Malformed),
        },
        Error::TeamDocument { reason } => match reason {
            TeamDocumentRejection::OutdatedUpdate => Pending(SpacePendingReason::Gap),
            TeamDocumentRejection::UnsupportedSchema => {
                Pending(SpacePendingReason::UnsupportedVersion)
            }
            TeamDocumentRejection::TooLarge => Rejected(SpaceRejection::TooLarge),
            _ => Rejected(SpaceRejection::Undecodable),
        },
        other => return Err(other),
    })
}

fn document_identity(document: &StoredSpaceDocument) -> Result<DocumentIdentity> {
    TeamDocumentKind::for_document(&document.name)
        .ok_or_else(|| refuse(RelaySpaceError::Malformed))
        .and_then(|kind| DocumentIdentity::new(&document.root, kind, &document.scope))
}

fn recovery_devices(devices: &[SpaceDevice]) -> Vec<&str> {
    devices
        .iter()
        .filter(|device| device.role == SpaceRole::Recovery)
        .map(|device| device.device_id.as_str())
        .collect()
}

fn epoch_record(row: &StoredSpaceEntry) -> Option<&[u8]> {
    match &row.kind {
        StoredSpaceEntryKind::Epoch { record } => Some(record),
        StoredSpaceEntryKind::Difference | StoredSpaceEntryKind::FullExport => None,
    }
}

fn accepted_record(row: &StoredSpaceEntry) -> Option<&[u8]> {
    epoch_record(row).filter(|_| row.state == StoredSpaceEntryState::Merged)
}

pub(crate) struct OpenSpace {
    store: Arc<SqlStore>,
    identity: Arc<SpaceIdentity>,
    space: SpaceId,
    keys: SpaceKeys,
    generation: u64,
    moved: Moved,
    outcome: PullOutcome,
}

impl OpenSpace {
    fn load(store: Arc<SqlStore>, identity: Arc<SpaceIdentity>, space: SpaceId) -> Result<Self> {
        let stored = store::get_space(&store, space.as_bytes())?
            .ok_or_else(|| refuse(RelaySpaceError::NotStored))?;
        let rows = store::list_space_entries(&store, space.as_bytes())?;
        let started = stored.space.admin_work.as_ref().and_then(|work| work.record.as_deref());
        let records = rows.iter().filter_map(|(_, row)| epoch_record(row)).chain(started);
        let head = RecordId::from_bytes(stored.space.head);
        let keys = SpaceKeys::pinned(space, head, &identity, records)?;
        if *keys.genesis().as_bytes() != stored.space.genesis {
            return Err(refuse(RelaySpaceError::ForeignBranch));
        }
        let moved = Moved { connected: true, ..Moved::default() };
        let generation = stored.generation;
        let outcome = PullOutcome::default();
        let mut open = Self { store, identity, space, keys, generation, moved, outcome };
        open.follow_stored_records(&rows)?;
        Ok(open)
    }

    fn rows(&self) -> Result<Vec<(u64, StoredSpaceEntry)>> {
        store::list_space_entries(&self.store, self.space.as_bytes())
    }

    fn follow_stored_records(&mut self, rows: &[(u64, StoredSpaceEntry)]) -> Result<()> {
        for record in rows.iter().filter_map(|(_, row)| accepted_record(row)) {
            if !self.keys.holds(RecordId::of(record)) {
                self.keys.accept(&self.identity, record)?;
                self.moved.head = true;
            }
        }
        Ok(())
    }

    pub(crate) fn position(&mut self) -> Result<(u64, Option<SpaceHash>)> {
        let stored = store::get_space(&self.store, self.space.as_bytes())?
            .ok_or_else(|| refuse(RelaySpaceError::NotStored))?;
        let rows = self.rows()?;
        self.follow_stored_records(&rows)?;
        self.generation = stored.generation;
        let held = rows.iter().find(|(seq, _)| *seq == stored.cursor).map(|(_, row)| row.hash);
        Ok((stored.cursor, held))
    }

    pub(crate) fn known(&self, listed: &[(u64, SpaceHash)]) -> Result<BTreeSet<SpaceHash>> {
        let held: BTreeSet<SpaceHash> = self.rows()?.iter().map(|(_, row)| row.hash).collect();
        Ok(listed.iter().map(|(_, hash)| *hash).filter(|hash| held.contains(hash)).collect())
    }

    pub(crate) fn missing_records(
        &self,
        present: &BTreeSet<SpaceHash>,
    ) -> Result<(Vec<(SpaceHash, Vec<u8>)>, QuotaClaim)> {
        let missing = self
            .rows()?
            .iter()
            .filter(|(_, row)| !present.contains(&row.hash))
            .filter_map(|(_, row)| accepted_record(row).map(|bytes| (row.hash, bytes.to_vec())))
            .collect();
        let claim = if self.is_admin() { QuotaClaim::OwnerReserve } else { QuotaClaim::Normal };
        Ok((missing, claim))
    }

    pub(crate) fn rewind(&mut self, listed: &[(u64, SpaceHash)]) -> Result<()> {
        self.outcome.rewound = true;
        store::rewind_space_cursor(&self.store, self.space.as_bytes(), listed)
    }

    pub(crate) fn forget(&self, seq: u64, hash: &SpaceHash) -> Result<()> {
        store::remove_space_entry(&self.store, self.space.as_bytes(), seq, hash).map(|_| ())
    }

    fn is_admin(&self) -> bool {
        self.keys.role_of(self.identity.device_id()).is_some_and(SpaceRole::is_admin)
    }

    fn owner(&self, identity: &DocumentIdentity) -> Result<Option<String>> {
        if !matches!(identity.kind(), TeamDocumentKind::Threads | TeamDocumentKind::ReviewState) {
            return Ok(None);
        }
        for (repository, link) in store::list_space_links(&self.store)? {
            if link.space != *self.space.as_bytes() || link.root != identity.root() {
                continue;
            }
            match require_claimable_document(&self.store, &identity.name(), &repository, false) {
                Ok(()) => return Ok(Some(repository)),
                Err(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    pub(crate) fn owned_documents(&self) -> Result<Vec<DocumentIdentity>> {
        let head = self.keys.head();
        let recorded = self
            .rows()?
            .iter()
            .any(|(_, row)| accepted_record(row).is_some_and(|bytes| RecordId::of(bytes) == head));
        if !recorded {
            return Err(refuse(RelaySpaceError::UnknownEpoch));
        }
        let mut owned = Vec::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let identity = document_identity(&document)?;
            if self.owner(&identity)?.is_some() {
                owned.push(identity);
            }
        }
        Ok(owned)
    }

    pub(crate) fn outgoing(&self, document: &DocumentIdentity) -> Result<Outgoing> {
        let name = document.name();
        let own = *self.identity.device_id().as_bytes();
        let current =
            |author: &SpaceHash| self.keys.role_of(DeviceId::from_bytes(*author)).is_some();
        let mut logged: Vec<OperationSpan> = Vec::new();
        let mut removed_author = false;
        for (_, row) in self.rows()? {
            if row.document.as_deref() != Some(name.as_str()) {
                continue;
            }
            match row.state {
                StoredSpaceEntryState::Rejected(_) if row.author == own => {
                    return Ok(Outgoing::Held);
                }
                StoredSpaceEntryState::Merged if current(&row.author) => {
                    removed_author &= row.kind != StoredSpaceEntryKind::FullExport;
                    logged.extend(row.spans);
                }
                StoredSpaceEntryState::Merged => removed_author = true,
                _ => {}
            }
        }
        let (form, claim) = if removed_author && self.is_admin() {
            logged.clear();
            (UpdateForm::FullExport, QuotaClaim::OwnerReserve)
        } else {
            (UpdateForm::Difference, QuotaClaim::Normal)
        };
        let sealed = NamedReplica::stored(&self.store, &name)?
            .document()
            .updates_since(&logged)?
            .iter()
            .map(|payload| SpaceEntry::seal(&self.keys, &self.identity, document, form, payload))
            .collect::<Result<_>>()?;
        Ok(Outgoing::Entries { sealed, claim })
    }

    pub(crate) fn due(&mut self) -> Result<Vec<Vec<(u64, SpaceHash)>>> {
        let moved = std::mem::take(&mut self.moved);
        let documents: BTreeMap<String, StoredSpaceDocument> =
            store::list_space_documents(&self.store, self.space.as_bytes())?
                .into_iter()
                .map(|document| (document.name.clone(), document))
                .collect();
        let mut alone = Vec::new();
        let mut together = Vec::new();
        for (seq, row) in self.rows()? {
            let changed = row.document.as_ref().is_some_and(|name| moved.documents.contains(name));
            let due = match row.state {
                StoredSpaceEntryState::Attempting(_) => {
                    alone.push(vec![(seq, row.hash)]);
                    false
                }
                StoredSpaceEntryState::Pending(SpacePendingReason::Gap) => {
                    moved.connected || changed
                }
                StoredSpaceEntryState::Pending(SpacePendingReason::UnknownEpoch) => {
                    moved.connected || moved.head
                }
                StoredSpaceEntryState::Pending(SpacePendingReason::UnsupportedVersion) => {
                    moved.connected
                }
                StoredSpaceEntryState::Rejected(
                    SpaceRejection::UnknownAuthor | SpaceRejection::NotAdmin,
                ) => {
                    (moved.connected || moved.head)
                        && self.keys.role_of(DeviceId::from_bytes(row.author)).is_some()
                }
                StoredSpaceEntryState::NotLinked => {
                    match row.document.as_ref().and_then(|name| documents.get(name)) {
                        Some(document) => self.owner(&document_identity(document)?)?.is_some(),
                        None => false,
                    }
                }
                StoredSpaceEntryState::Merged | StoredSpaceEntryState::Rejected(_) => false,
            };
            if due {
                together.push((seq, row.hash));
            }
        }
        if !together.is_empty() {
            alone.push(together);
        }
        Ok(alone)
    }

    pub(crate) fn finish(&mut self) -> Result<PullOutcome> {
        let now = timestamp()?;
        let mut outcome = std::mem::take(&mut self.outcome);
        for (_, row) in self.rows()? {
            if now.saturating_sub(row.seen_at) < OVERDUE_SECONDS {
                continue;
            }
            match row.state {
                StoredSpaceEntryState::Pending(SpacePendingReason::UnknownEpoch) => {
                    outcome.overdue_records += 1;
                }
                StoredSpaceEntryState::Pending(SpacePendingReason::Gap) => {
                    outcome.overdue_gaps += 1;
                }
                _ => {}
            }
        }
        Ok(outcome)
    }

    fn accept(&mut self, signer: DeviceId, record: &[u8]) -> Result<StoredSpaceEntryState> {
        let before = self.keys.status().devices;
        let signed_by_recovery = self.keys.role_of(signer) == Some(SpaceRole::Recovery);
        match self.keys.accept(&self.identity, record) {
            Ok(Acceptance::Unchanged) => Ok(StoredSpaceEntryState::Merged),
            Ok(Acceptance::Advanced) => {
                let after = self.keys.status().devices;
                self.moved.head = true;
                self.outcome.accepted_records.push(AcceptedRecord {
                    signer,
                    signed_by_recovery,
                    recovery_changed: recovery_devices(&before) != recovery_devices(&after),
                    removed_devices: before
                        .into_iter()
                        .filter(|old| after.iter().all(|new| new.device_id != old.device_id))
                        .collect(),
                });
                Ok(StoredSpaceEntryState::Merged)
            }
            Err(error) => {
                let state = refused_state(error)?;
                if state == StoredSpaceEntryState::Rejected(SpaceRejection::ForeignBranch) {
                    self.outcome.foreign_records.push(signer);
                }
                Ok(state)
            }
        }
    }

    fn survey(
        &mut self,
        hash: SpaceHash,
        bytes: &[u8],
        held: Option<&StoredSpaceEntry>,
        now: i64,
    ) -> Result<(StoredSpaceEntry, bool)> {
        let attempts = match held.map(|row| row.state) {
            Some(StoredSpaceEntryState::Attempting(attempts)) => attempts,
            _ => 0,
        };
        let mut row = StoredSpaceEntry {
            hash,
            size: u64::try_from(bytes.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?,
            kind: StoredSpaceEntryKind::Difference,
            document: None,
            author: SpaceHash::default(),
            spans: Vec::new(),
            seen_at: held.map_or(now, |row| row.seen_at),
            state: StoredSpaceEntryState::Attempting(attempts),
        };
        match SpaceEntry::header(bytes, self.space) {
            Err(error) => row.state = refused_state(error)?,
            Ok(EntryHeader::Update { author }) => {
                row.author = *author.as_bytes();
                return Ok((row, true));
            }
            Ok(EntryHeader::Record { author }) => {
                row.author = *author.as_bytes();
                if bytes.len() > store::MAX_EPOCH_RECORD_BYTES {
                    row.state = StoredSpaceEntryState::Rejected(SpaceRejection::TooLarge);
                } else {
                    row.kind = StoredSpaceEntryKind::Epoch { record: bytes.to_vec() };
                    row.state = self.accept(author, bytes)?;
                }
            }
        }
        Ok((row, false))
    }

    fn place(
        &self,
        row: &mut StoredSpaceEntry,
        bytes: &[u8],
        documents: &mut Vec<StoredSpaceDocument>,
    ) -> Result<Option<VerifiedUpdate>> {
        let update = match SpaceEntry::open(bytes, &self.keys) {
            Ok(update) => update,
            Err(error) => {
                row.state = refused_state(error)?;
                return Ok(None);
            }
        };
        let UpdateOrigin::Space { identity, .. } = update.origin() else {
            return Err(refuse(RelaySpaceError::WrongSpace));
        };
        row.kind = match update.form() {
            UpdateForm::Difference => StoredSpaceEntryKind::Difference,
            UpdateForm::FullExport => StoredSpaceEntryKind::FullExport,
        };
        row.document = Some(update.document().to_owned());
        documents.push(StoredSpaceDocument {
            name: update.document().to_owned(),
            root: identity.root().to_owned(),
            scope: identity.scope().to_owned(),
        });
        let spans = update.spans()?;
        row.state = match row.state {
            _ if spans.len() > store::MAX_ENTRY_SPANS => {
                StoredSpaceEntryState::Rejected(SpaceRejection::TooLarge)
            }
            _ if self.owner(identity)?.is_none() => StoredSpaceEntryState::NotLinked,
            StoredSpaceEntryState::Attempting(attempts) if attempts < MAX_CRASHED_ATTEMPTS => {
                StoredSpaceEntryState::Attempting(attempts + 1)
            }
            _ => StoredSpaceEntryState::Rejected(SpaceRejection::Crashed),
        };
        let mergeable = matches!(row.state, StoredSpaceEntryState::Attempting(_));
        if mergeable {
            row.spans = spans;
        }
        Ok(mergeable.then_some(update))
    }

    pub(crate) fn ingest(&mut self, after: u64, arrivals: Vec<Arrival>) -> Result<()> {
        let held: BTreeMap<SpaceHash, StoredSpaceEntry> =
            self.rows()?.into_iter().map(|(_, row)| (row.hash, row)).collect();
        let now = timestamp()?;
        let head = self.keys.head();
        let mut rows = Vec::with_capacity(arrivals.len());
        for arrival in arrivals {
            let known = held.get(&arrival.hash);
            let (row, update) = match (arrival.bytes, known) {
                (Some(bytes), known) => {
                    let (row, update) = self.survey(arrival.hash, &bytes, known, now)?;
                    (row, update.then_some(bytes))
                }
                (None, Some(row)) => (row.clone(), None),
                (None, None) => return Err(refuse(RelaySpaceError::Interrupted)),
            };
            rows.push((arrival.seq, row, update));
        }
        let mut page =
            SpaceLogPage { after, generation: self.generation, ..SpaceLogPage::default() };
        let mut candidates: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        for (seq, mut row, bytes) in rows {
            if let Some(bytes) = bytes
                && let Some(update) = self.place(&mut row, &bytes, &mut page.documents)?
            {
                let candidate = Candidate { seq, row: row.clone(), update };
                candidates
                    .entry(candidate.update.document().to_owned())
                    .or_default()
                    .push(candidate);
            }
            page.entries.push((seq, row));
        }
        if self.keys.head() != head {
            let role = self
                .keys
                .role_of(self.identity.device_id())
                .ok_or_else(|| refuse(RelaySpaceError::DeviceRemoved))?;
            page.head = Some((*self.keys.head().as_bytes(), role));
        }
        store::commit_space_page(&self.store, self.space.as_bytes(), &page)?;
        let mut waiting: BTreeMap<u64, StoredSpaceEntry> = candidates
            .values()
            .flatten()
            .map(|candidate| (candidate.seq, candidate.row.clone()))
            .collect();
        for (name, group) in candidates {
            let settled = match self.merge(&name, group) {
                Ok(settled) => settled,
                Err(error) => {
                    self.settle(waiting.into_iter().map(|(seq, row)| {
                        (seq, row, StoredSpaceEntryState::Pending(SpacePendingReason::Gap))
                    }))?;
                    return Err(error);
                }
            };
            for (seq, ..) in &settled {
                waiting.remove(seq);
            }
            self.settle(settled)?;
        }
        Ok(())
    }

    fn settle(
        &self,
        rows: impl IntoIterator<Item = (u64, StoredSpaceEntry, StoredSpaceEntryState)>,
    ) -> Result<()> {
        let mut entries: Vec<(u64, StoredSpaceEntry)> = rows
            .into_iter()
            .map(|(seq, row, state)| (seq, StoredSpaceEntry { state, ..row }))
            .collect();
        entries.sort_by_key(|(seq, _)| *seq);
        let page = SpaceLogPage { generation: self.generation, entries, ..SpaceLogPage::default() };
        store::commit_space_page(&self.store, self.space.as_bytes(), &page)
    }

    fn merge(
        &mut self,
        name: &str,
        mut waiting: Vec<Candidate>,
    ) -> Result<Vec<(u64, StoredSpaceEntry, StoredSpaceEntryState)>> {
        let owner = match waiting.first().map(|candidate| candidate.update.origin()) {
            Some(UpdateOrigin::Space { identity, .. }) => self.owner(identity)?,
            Some(UpdateOrigin::Repository(_)) | None => None,
        };
        let claimed = match owner {
            Some(owner) => {
                store::claim_team_document(&self.store, name, &owner, ForeignOwner::Keep)?
            }
            None => false,
        };
        if !claimed {
            return Ok(waiting
                .into_iter()
                .map(|candidate| (candidate.seq, candidate.row, StoredSpaceEntryState::NotLinked))
                .collect());
        }
        let replica = NamedReplica::stored(&self.store, name)?;
        let updates: Vec<&VerifiedUpdate> =
            waiting.iter().map(|candidate| &candidate.update).collect();
        let together = updates.len() > 1 && replica.apply_together(&updates).is_ok();
        let mut settled = Vec::with_capacity(waiting.len());
        let mut merged = 0;
        while !waiting.is_empty() {
            let before = waiting.len();
            let mut gaps = Vec::new();
            for candidate in waiting {
                let applied = if together {
                    Ok(())
                } else {
                    replica.apply(&candidate.update, self.identity.device_id())
                };
                let state = match applied {
                    Ok(()) => StoredSpaceEntryState::Merged,
                    Err(error) => refused_state(error)?,
                };
                match state {
                    StoredSpaceEntryState::Pending(SpacePendingReason::Gap) => {
                        gaps.push(candidate);
                        continue;
                    }
                    StoredSpaceEntryState::Merged => merged += 1,
                    StoredSpaceEntryState::Rejected(SpaceRejection::ReusedOperation) => {
                        let author = candidate.update.signer();
                        self.outcome.reused_operations.push((name.to_owned(), author));
                    }
                    _ => {}
                }
                settled.push((candidate.seq, candidate.row, state));
            }
            waiting = gaps;
            if waiting.len() == before {
                break;
            }
        }
        let gap = StoredSpaceEntryState::Pending(SpacePendingReason::Gap);
        settled.extend(waiting.into_iter().map(|candidate| (candidate.seq, candidate.row, gap)));
        if merged > 0 {
            fold_local_store(&self.store, &replica)?;
            self.moved.documents.insert(name.to_owned());
            self.outcome.merged += merged;
        }
        Ok(settled)
    }
}
