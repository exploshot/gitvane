use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Serialize, Serializer};
use shared_errors::{Error, RelaySpaceError, Result, TeamDocumentRejection};
use shared_types::{OperationSpan, QuotaClaim, SpaceRole};
use store::{
    ForeignOwner, SpaceHash, SpaceLogPage, SpacePendingReason, SpaceRejection, SqlStore,
    StoredSpaceDocument, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState,
};
use team_docs::{
    Acceptance, DeviceId, DocumentIdentity, EntryHeader, HeldOperations, RecordId, SpaceEntry,
    SpaceId, SpaceIdentity, SpaceKeys, TeamDocumentKind, UpdateForm, UpdateOrigin, VerifiedUpdate,
    devices_hex, refuse,
};

use crate::blocking::run_blocking;
use crate::local_review_quality::timestamp;
use crate::team_document_access::require_claimable_document;
use crate::team_document_generations::Generations;
use crate::team_document_sync::{NamedReplica, fold_local_store};

const OPERATION: &str = "space_sync";
const MAX_CRASHED_ATTEMPTS: u8 = 2;
const RETRY: StoredSpaceEntryState = StoredSpaceEntryState::Pending(SpacePendingReason::Gap);
const REUSED: StoredSpaceEntryState =
    StoredSpaceEntryState::Rejected(SpaceRejection::ReusedOperation);
const OVERDUE_SECONDS: i64 = 60 * 60;
const SETTLE_ROWS: usize = 500;

fn authors_hex<S: Serializer>(
    operations: &[(String, DeviceId)],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.collect_seq(operations.iter().map(|(document, author)| (document, author.to_hex())))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullOutcome {
    pub merged: usize,
    pub rewound: bool,
    #[serde(serialize_with = "devices_hex")]
    pub foreign_records: Vec<DeviceId>,
    #[serde(serialize_with = "authors_hex")]
    pub reused_operations: Vec<(String, DeviceId)>,
    pub overdue_records: usize,
    pub overdue_gaps: usize,
    pub unsaved_entries: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakenVersion {
    pub document: String,
    pub copy: PathBuf,
    #[serde(serialize_with = "devices_hex")]
    pub refused: Vec<DeviceId>,
    pub dropped: usize,
}

pub(crate) struct Arrival {
    pub(crate) seq: u64,
    pub(crate) hash: SpaceHash,
    pub(crate) bytes: Option<Vec<u8>>,
}

pub(crate) struct MissingRecords {
    pub(crate) records: Vec<Vec<u8>>,
    pub(crate) claim: QuotaClaim,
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

impl Candidate {
    fn settled(self, state: StoredSpaceEntryState) -> (u64, StoredSpaceEntry) {
        (self.seq, StoredSpaceEntry { state, ..self.row })
    }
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

    pub(crate) fn store(&self) -> Result<Arc<SqlStore>> {
        let open = self.open.as_ref().ok_or_else(|| refuse(RelaySpaceError::Interrupted))?;
        Ok(Arc::clone(&open.store))
    }

    pub(crate) fn is_intact(&self) -> bool {
        self.open.is_some()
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

pub(crate) fn space_devices(
    store: &SqlStore,
    identity: &SpaceIdentity,
) -> Result<HashSet<DeviceId>> {
    let mut devices = HashSet::new();
    for (space, record) in store::list_spaces(store)? {
        let rows = store::list_space_entries(store, &space)?;
        let started = record.space.admin_work.as_ref().and_then(|work| work.record.as_deref());
        let records = rows.iter().filter_map(|(_, row)| accepted_record(row)).chain(started);
        let head = RecordId::from_bytes(record.space.head);
        let keys = SpaceKeys::pinned(SpaceId::from_bytes(space), head, identity, records)?;
        devices.extend(keys.past_and_present_devices());
    }
    Ok(devices)
}

pub(crate) fn document_identity(
    document: &StoredSpaceDocument,
) -> Result<Option<DocumentIdentity>> {
    TeamDocumentKind::for_document(&document.name)
        .map(|kind| DocumentIdentity::new(&document.root, kind, &document.scope))
        .transpose()
}

pub(crate) fn accepted_record(row: &StoredSpaceEntry) -> Option<&[u8]> {
    match &row.kind {
        StoredSpaceEntryKind::Epoch { record }
            if row.state == StoredSpaceEntryState::Merged && !record.is_empty() =>
        {
            Some(record)
        }
        _ => None,
    }
}

pub(crate) struct OpenSpace {
    pub(crate) store: Arc<SqlStore>,
    pub(crate) identity: Arc<SpaceIdentity>,
    pub(crate) space: SpaceId,
    pub(crate) keys: SpaceKeys,
    pub(crate) opened_programmes: BTreeSet<String>,
    generation: u64,
    relisted: bool,
    list_in_doubt: bool,
    vanished: Vec<StoredSpaceEntry>,
    moved: Moved,
    outcome: PullOutcome,
}

impl OpenSpace {
    pub(crate) fn load(
        store: Arc<SqlStore>,
        identity: Arc<SpaceIdentity>,
        space: SpaceId,
    ) -> Result<Self> {
        let stored = store::get_space(&store, space.as_bytes())?
            .ok_or_else(|| refuse(RelaySpaceError::NotStored))?;
        let rows = store::list_space_entries(&store, space.as_bytes())?;
        let started = stored.space.admin_work.as_ref().and_then(|work| work.record.as_deref());
        let records = rows.iter().filter_map(|(_, row)| accepted_record(row)).chain(started);
        let head = RecordId::from_bytes(stored.space.head);
        let keys = SpaceKeys::pinned(space, head, &identity, records)?;
        if *keys.genesis().as_bytes() != stored.space.genesis {
            return Err(refuse(RelaySpaceError::ForeignBranch));
        }
        let moved = Moved { connected: true, ..Moved::default() };
        let mut open = Self {
            store,
            identity,
            space,
            keys,
            opened_programmes: BTreeSet::new(),
            generation: stored.generation,
            relisted: false,
            list_in_doubt: true,
            vanished: Vec::new(),
            moved,
            outcome: PullOutcome::default(),
        };
        open.follow_stored_records(&rows)?;
        Ok(open)
    }

    pub(crate) fn rows(&self) -> Result<Vec<(u64, StoredSpaceEntry)>> {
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

    pub(crate) fn position(&mut self) -> Result<(u64, u64)> {
        let stored = store::get_space(&self.store, self.space.as_bytes())?
            .ok_or_else(|| refuse(RelaySpaceError::NotStored))?;
        self.follow_stored_records(&self.rows()?)?;
        self.generation = stored.generation;
        let after = if self.list_in_doubt { 0 } else { stored.cursor.saturating_sub(1) };
        Ok((after, stored.cursor))
    }

    pub(crate) fn unread(
        &mut self,
        (after, cursor): (u64, u64),
        mut listed: Vec<(u64, SpaceHash)>,
    ) -> Result<Option<Vec<(u64, SpaceHash)>>> {
        let tail = listed.split_off(listed.partition_point(|(seq, _)| *seq <= cursor));
        let mut read = self.rows()?;
        read.retain(|(seq, _)| *seq <= cursor);
        let compared = read.iter().filter(|(seq, _)| *seq > after);
        if !compared.map(|(seq, row)| (*seq, row.hash)).eq(listed) {
            return Ok(None);
        }
        let mut read: BTreeSet<SpaceHash> = read.into_iter().map(|(_, row)| row.hash).collect();
        self.list_in_doubt = tail.iter().any(|(_, hash)| !read.insert(*hash));
        Ok(Some(tail))
    }

    pub(crate) fn known(&self, listed: &[(u64, SpaceHash)]) -> Result<BTreeSet<SpaceHash>> {
        let held: BTreeSet<SpaceHash> = self.rows()?.iter().map(|(_, row)| row.hash).collect();
        Ok(listed.iter().map(|(_, hash)| *hash).filter(|hash| held.contains(hash)).collect())
    }

    pub(crate) fn version_entries(&self, name: &str) -> Result<Vec<(u64, SpaceHash)>> {
        let mut rows = self.rows()?;
        rows.retain(|(_, row)| row.document.as_deref() == Some(name));
        if !rows.iter().any(|(_, row)| row.state == REUSED) {
            return Err(refuse(RelaySpaceError::NoSpaceVersion));
        }
        let mut seen = BTreeSet::new();
        Ok(rows
            .into_iter()
            .filter(|(_, row)| {
                matches!(row.state, StoredSpaceEntryState::Merged | REUSED | RETRY)
                    && seen.insert(row.hash)
            })
            .map(|(seq, row)| (seq, row.hash))
            .collect())
    }

    pub(crate) fn take_version(
        &mut self,
        name: &str,
        read: Vec<(SpaceHash, Vec<u8>)>,
    ) -> Result<TakenVersion> {
        let document = store::list_space_documents(&self.store, self.space.as_bytes())?
            .into_iter()
            .find(|document| document.name == name)
            .ok_or_else(|| refuse(RelaySpaceError::NoSpaceVersion))?;
        let generations = Generations::load(&self.store)?;
        let identity =
            document_identity(&document)?.ok_or_else(|| refuse(RelaySpaceError::Malformed))?;
        if self.owner(&generations, &identity)?.is_none() {
            return Err(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere });
        }
        let mut waiting = Vec::new();
        for (hash, bytes) in read {
            match SpaceEntry::open(&bytes, &self.keys) {
                Ok(update) => waiting.push((hash, update)),
                Err(error) => {
                    refused_state(error)?;
                }
            }
        }
        let taken = NamedReplica::empty(name)?;
        let mut applied: BTreeMap<SpaceHash, Vec<OperationSpan>> = BTreeMap::new();
        loop {
            let before = waiting.len();
            let mut gaps = Vec::new();
            for (hash, update) in waiting {
                match taken.apply(&update, self.identity.device_id()) {
                    Ok(()) => {
                        applied.insert(hash, update.spans()?);
                    }
                    Err(error) => {
                        if refused_state(error)? == RETRY {
                            gaps.push((hash, update));
                        }
                    }
                }
            }
            waiting = gaps;
            if waiting.len() == before {
                break;
            }
        }
        if applied.is_empty() {
            return Err(refuse(RelaySpaceError::NoSpaceVersion));
        }
        let held = store::list_team_changes(&self.store, name)?;
        let own = NamedReplica::stored(&self.store, name)?.document().snapshot()?;
        let copy = store::keep_team_document_copy(&self.store, &own)?;
        let snapshot = taken.document().snapshot()?;
        generations.forget_copy(&self.store, name)?;
        store::replace_team_changes(&self.store, name, &held, &snapshot)?;
        let mut refused = Vec::new();
        let mut dropped = BTreeSet::new();
        let mut settled = Vec::new();
        for (seq, row) in self.rows()? {
            if row.document.as_deref() != Some(name) {
                continue;
            }
            match applied.get(&row.hash) {
                Some(spans) if row.state == REUSED || row.state == RETRY => {
                    let state = StoredSpaceEntryState::Merged;
                    settled.push((seq, StoredSpaceEntry { state, spans: spans.clone(), ..row }));
                }
                Some(_) => {}
                None if row.state == REUSED => {
                    let author = DeviceId::from_bytes(row.author);
                    if !refused.contains(&author) {
                        refused.push(author);
                    }
                }
                None if row.state == StoredSpaceEntryState::Merged => {
                    dropped.insert(row.hash);
                }
                None => {}
            }
        }
        for part in settled.chunks(SETTLE_ROWS) {
            self.settle(part.to_vec(), Vec::new())?;
        }
        let dropped = dropped.len();
        Ok(TakenVersion { document: name.to_owned(), copy, refused, dropped })
    }

    pub(crate) fn missing_records(&self, present: &BTreeSet<SpaceHash>) -> Result<MissingRecords> {
        let records = self
            .rows()?
            .iter()
            .filter(|(_, row)| !present.contains(&row.hash))
            .filter_map(|(_, row)| accepted_record(row).map(<[u8]>::to_vec))
            .collect();
        let claim = if self.is_admin() { QuotaClaim::OwnerReserve } else { QuotaClaim::Normal };
        Ok(MissingRecords { records, claim })
    }

    pub(crate) fn rewind(&mut self, listed: &[(u64, SpaceHash)], lost: bool) -> Result<()> {
        let rows = self.rows()?;
        let places: BTreeMap<u64, SpaceHash> = listed.iter().copied().collect();
        let present: BTreeSet<SpaceHash> = places.values().copied().collect();
        let taken =
            rows.iter().any(|(seq, row)| places.get(seq).is_some_and(|hash| *hash != row.hash));
        let shorter = rows.last().map(|(seq, _)| seq) > places.last_key_value().map(|(seq, _)| seq);
        self.keep_opened_programmes()?;
        store::rewind_space_cursor(&self.store, self.space.as_bytes(), listed)?;
        self.outcome.rewound |= lost || taken || shorter;
        self.moved.connected = true;
        self.list_in_doubt = false;
        self.vanished.extend(rows.into_iter().map(|(_, row)| row).filter(|row| {
            row.state == StoredSpaceEntryState::Merged
                && !row.spans.is_empty()
                && !present.contains(&row.hash)
                && self.keys.role_of(DeviceId::from_bytes(row.author)).is_some()
        }));
        Ok(())
    }

    pub(crate) fn doubt_list(&mut self) {
        self.list_in_doubt = true;
    }

    pub(crate) fn reconnect(&mut self, listed: bool) {
        self.moved.connected = true;
        self.relisted = listed;
        self.list_in_doubt = !listed;
    }

    pub(crate) fn must_list_again(&mut self) -> Result<bool> {
        if !self.relisted {
            self.relisted = self.rows()?.iter().any(|(_, row)| {
                matches!(
                    row.state,
                    StoredSpaceEntryState::Pending(
                        SpacePendingReason::UnknownEpoch | SpacePendingReason::Gap
                    )
                )
            });
            self.list_in_doubt |= self.relisted;
        }
        Ok(self.list_in_doubt)
    }

    pub(crate) fn count_unsaved(&mut self) -> Result<()> {
        let vanished = std::mem::take(&mut self.vanished);
        if vanished.is_empty() || self.outcome.rewound {
            return Ok(());
        }
        let rows = self.rows()?;
        let superseded = self.superseded_documents()?;
        let generations = Generations::load(&self.store)?;
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let Some(identity) = document_identity(&document)? else { continue };
            let concerns = |row: &StoredSpaceEntry| {
                row.state == StoredSpaceEntryState::Merged
                    && row.document.as_deref() == Some(document.name.as_str())
            };
            let lost: Vec<&StoredSpaceEntry> =
                vanished.iter().filter(|row| concerns(row)).collect();
            if lost.is_empty()
                || superseded.contains(&document.name)
                || self.owner(&generations, &identity)?.is_none()
            {
                continue;
            }
            let logged: Vec<OperationSpan> = rows
                .iter()
                .filter(|(_, row)| concerns(row))
                .flat_map(|(_, row)| row.spans.iter().copied())
                .collect();
            let held = HeldOperations::of(&logged);
            self.outcome.unsaved_entries +=
                lost.iter().filter(|row| !held.include(&row.spans)).count();
        }
        Ok(())
    }

    pub(crate) fn is_admin(&self) -> bool {
        self.keys.role_of(self.identity.device_id()).is_some_and(SpaceRole::is_admin)
    }

    pub(crate) fn owner(
        &self,
        generations: &Generations,
        identity: &DocumentIdentity,
    ) -> Result<Option<String>> {
        if !matches!(
            identity.kind(),
            TeamDocumentKind::Threads
                | TeamDocumentKind::ReviewState
                | TeamDocumentKind::Multiplan
                | TeamDocumentKind::WeeklyTotals
                | TeamDocumentKind::CodeNotes
        ) || !identity.belongs_to(self.space)
            || generations.is_closed(identity)
        {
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
        if identity.kind() == TeamDocumentKind::WeeklyTotals {
            return store::team_document_repository(&self.store, &identity.name());
        }
        Ok(None)
    }

    pub(crate) fn recorded(&self, record: RecordId) -> Result<bool> {
        let rows = self.rows()?;
        let mut accepted = rows.iter().filter_map(|(_, row)| accepted_record(row));
        Ok(accepted.any(|bytes| RecordId::of(bytes) == record))
    }

    pub(crate) fn owned_documents(&self) -> Result<Vec<DocumentIdentity>> {
        if !self.recorded(self.keys.head())? {
            return Err(refuse(RelaySpaceError::UnknownEpoch));
        }
        let superseded = self.superseded_documents()?;
        let generations = Generations::load(&self.store)?;
        let mut owned = Vec::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let Some(identity) = document_identity(&document)? else { continue };
            if !superseded.contains(&document.name)
                && self.owner(&generations, &identity)?.is_some()
            {
                owned.push(identity);
            }
        }
        Ok(owned)
    }

    pub(crate) fn outgoing(
        &self,
        document: &DocumentIdentity,
        exports_only: bool,
    ) -> Result<Outgoing> {
        let name = document.name();
        let own = *self.identity.device_id().as_bytes();
        let rows = self.rows()?;
        let merged: BTreeSet<SpaceHash> = rows
            .iter()
            .filter(|(_, row)| row.state == StoredSpaceEntryState::Merged)
            .map(|(_, row)| row.hash)
            .collect();
        let mut logged: Vec<OperationSpan> = Vec::new();
        let mut orphaned = Vec::new();
        for (_, row) in rows {
            if row.document.as_deref() != Some(name.as_str()) {
                continue;
            }
            if !merged.contains(&row.hash) {
                let refused = matches!(row.state, StoredSpaceEntryState::Rejected(_));
                if row.author == own && refused && row.state != REUSED {
                    return Ok(Outgoing::Held);
                }
                continue;
            }
            match self.keys.role_of(DeviceId::from_bytes(row.author)) {
                None => orphaned.push(row.spans),
                Some(role) if role.is_admin() || row.kind != StoredSpaceEntryKind::FullExport => {
                    logged.extend(row.spans);
                }
                Some(_) => {}
            }
        }
        let held = HeldOperations::of(&logged);
        let export = self.is_admin() && orphaned.iter().any(|spans| !held.include(spans));
        let (form, claim) = if export {
            (UpdateForm::FullExport, QuotaClaim::OwnerReserve)
        } else {
            (UpdateForm::Difference, QuotaClaim::Normal)
        };
        let nothing = Outgoing::Entries { sealed: Vec::new(), claim };
        if exports_only && !export {
            return Ok(nothing);
        }
        let replica = NamedReplica::stored(&self.store, &name)?;
        if self.owner(&Generations::load(&self.store)?, document)?.is_none() {
            return Ok(nothing);
        }
        let sealed = replica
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
        let generations = Generations::load(&self.store)?;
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
                        Some(document) => match document_identity(document)? {
                            Some(identity) => self.owner(&generations, &identity)?.is_some(),
                            None => false,
                        },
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
        let mut gaps = Vec::new();
        for (_, row) in self.rows()? {
            if now.saturating_sub(row.seen_at) < OVERDUE_SECONDS {
                continue;
            }
            match row.state {
                StoredSpaceEntryState::Pending(SpacePendingReason::UnknownEpoch) => {
                    outcome.overdue_records += 1;
                }
                StoredSpaceEntryState::Pending(SpacePendingReason::Gap) => gaps.push(row.document),
                _ => {}
            }
        }
        if !gaps.is_empty() {
            let superseded = self.superseded_documents()?;
            gaps.retain(|name| name.as_ref().is_none_or(|name| !superseded.contains(name)));
            outcome.overdue_gaps += gaps.len();
        }
        Ok(outcome)
    }

    fn accept(&mut self, signer: DeviceId, record: &[u8]) -> Result<StoredSpaceEntryState> {
        match self.keys.accept(&self.identity, record) {
            Ok(Acceptance::Unchanged) => Ok(StoredSpaceEntryState::Merged),
            Ok(Acceptance::Advanced) => {
                self.moved.head = true;
                Ok(StoredSpaceEntryState::Merged)
            }
            Err(error) => {
                let state = refused_state(error)?;
                let foreign = StoredSpaceEntryState::Rejected(SpaceRejection::ForeignBranch);
                if state == foreign && signer != self.identity.device_id() {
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
    ) -> Result<StoredSpaceEntry> {
        let mut row = StoredSpaceEntry {
            hash,
            size: u64::try_from(bytes.len()).map_err(|_| refuse(RelaySpaceError::TooLarge))?,
            kind: StoredSpaceEntryKind::Difference,
            document: None,
            author: SpaceHash::default(),
            spans: Vec::new(),
            seen_at: held.map_or(now, |row| row.seen_at),
            state: match held.map(|row| row.state) {
                Some(StoredSpaceEntryState::Attempting(MAX_CRASHED_ATTEMPTS..)) => {
                    StoredSpaceEntryState::Rejected(SpaceRejection::Crashed)
                }
                Some(StoredSpaceEntryState::Attempting(attempts)) => {
                    StoredSpaceEntryState::Attempting(attempts + 1)
                }
                _ => StoredSpaceEntryState::Attempting(1),
            },
        };
        match SpaceEntry::header(bytes, self.space) {
            Err(error) => row.state = refused_state(error)?,
            Ok(EntryHeader::Update { author }) => row.author = *author.as_bytes(),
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
        Ok(row)
    }

    fn place(
        &self,
        row: &mut StoredSpaceEntry,
        bytes: &[u8],
    ) -> Result<Option<(StoredSpaceDocument, VerifiedUpdate)>> {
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
        let document = StoredSpaceDocument {
            name: update.document().to_owned(),
            root: identity.root().to_owned(),
            scope: identity.scope().to_owned(),
        };
        row.spans = update.spans()?;
        if row.spans.len() > store::MAX_ENTRY_SPANS {
            row.spans = Vec::new();
            row.state = StoredSpaceEntryState::Rejected(SpaceRejection::TooLarge);
        }
        Ok(Some((document, update)))
    }

    pub(crate) fn ingest(&mut self, after: u64, arrivals: Vec<Arrival>) -> Result<()> {
        let held: BTreeMap<SpaceHash, StoredSpaceEntry> =
            self.rows()?.into_iter().rev().map(|(_, row)| (row.hash, row)).collect();
        let now = timestamp()?;
        let head = self.keys.head();
        let mut page =
            SpaceLogPage { after, generation: self.generation, ..SpaceLogPage::default() };
        let mut unread = Vec::new();
        for Arrival { seq, hash, bytes } in arrivals {
            let row = match (bytes, held.get(&hash)) {
                (Some(bytes), held) => {
                    let row = self.survey(hash, &bytes, held, now)?;
                    if matches!(row.state, StoredSpaceEntryState::Attempting(_)) {
                        unread.push((seq, row.clone(), bytes));
                    }
                    row
                }
                (None, Some(row)) => row.clone(),
                (None, None) => return Err(refuse(RelaySpaceError::Interrupted)),
            };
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
        self.absorb(unread)
    }

    fn absorb(&mut self, unread: Vec<(u64, StoredSpaceEntry, Vec<u8>)>) -> Result<()> {
        let mut documents = BTreeMap::new();
        let mut candidates: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        let mut settled = Vec::new();
        let mut failure = Ok(());
        for (seq, mut row, bytes) in unread {
            match self.place(&mut row, &bytes) {
                Ok(Some((document, update))) => {
                    self.list_in_doubt |= row.kind == StoredSpaceEntryKind::FullExport;
                    let name = document.name.clone();
                    if matches!(row.state, StoredSpaceEntryState::Attempting(_)) {
                        let candidate = Candidate { seq, row, update };
                        candidates.entry(name.clone()).or_default().push(candidate);
                    } else {
                        settled.push((seq, row));
                    }
                    if TeamDocumentKind::for_document(&name) != Some(TeamDocumentKind::CodeNotes) {
                        documents.insert(name, document);
                    }
                }
                Ok(None) => settled.push((seq, row)),
                Err(error) => {
                    settled.push((seq, StoredSpaceEntry { state: RETRY, ..row }));
                    failure = Err(error);
                }
            }
        }
        self.settle(settled, documents.into_values().collect())?;
        for (name, group) in candidates {
            let retried = group
                .iter()
                .map(|candidate| {
                    (candidate.seq, StoredSpaceEntry { state: RETRY, ..candidate.row.clone() })
                })
                .collect();
            let rows = match self.merge(&name, group) {
                Ok(rows) => rows,
                Err(error) => {
                    failure = Err(error);
                    retried
                }
            };
            self.settle(rows, Vec::new())?;
        }
        failure
    }

    fn settle(
        &self,
        mut entries: Vec<(u64, StoredSpaceEntry)>,
        documents: Vec<StoredSpaceDocument>,
    ) -> Result<()> {
        if entries.is_empty() && documents.is_empty() {
            return Ok(());
        }
        entries.sort_by_key(|(seq, _)| *seq);
        let generation = self.generation;
        let page = SpaceLogPage { generation, entries, documents, ..SpaceLogPage::default() };
        store::commit_space_page(&self.store, self.space.as_bytes(), &page)
    }

    fn merge(
        &mut self,
        name: &str,
        mut waiting: Vec<Candidate>,
    ) -> Result<Vec<(u64, StoredSpaceEntry)>> {
        let owner = match waiting.first().map(|candidate| candidate.update.origin()) {
            Some(UpdateOrigin::Space { identity, .. }) => {
                self.owner(&Generations::load(&self.store)?, identity)?
            }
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
                .map(|candidate| candidate.settled(StoredSpaceEntryState::NotLinked))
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
                settled.push(candidate.settled(state));
            }
            waiting = gaps;
            if waiting.len() == before {
                break;
            }
        }
        settled.extend(waiting.into_iter().map(|candidate| candidate.settled(RETRY)));
        if merged > 0 {
            fold_local_store(&self.store, &replica)?;
            self.moved.documents.insert(name.to_owned());
            self.outcome.merged += merged;
        }
        Ok(settled)
    }
}
