use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::memory_key_vault::memory_vault;
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use shared_types::{DiffSide, LocalReviewAuthor, QuotaClaim, ReviewAnchor};
use store::{
    ForeignOwner, SpaceHash, SpaceLogPage, SpaceRejection, SqlStore, StoredSpace,
    StoredSpaceDocument, StoredSpaceEntry, StoredSpaceEntryKind, StoredSpaceEntryState,
    StoredSpaceLink,
};
use team_docs::{
    CommentMeta, DeviceCode, DeviceKey, DocumentIdentity, RecordId, Seat, SpaceChange, SpaceEntry,
    SpaceId, SpaceIdentity, SpaceKeys, TeamDocument, TeamDocumentKind, ThreadAnchor, Threads,
    UpdateForm,
};
use tempfile::TempDir;
use workspace_runtime::gitvane_account::RelayFuture;
use workspace_runtime::space_admin::notices;
use workspace_runtime::space_log::{Replacement, SpaceLog};
use workspace_runtime::space_replica::{PullOutcome, SpaceReplica};
use workspace_runtime::space_sync::{PublishOutcome, make_room, publish, pull, take_space_version};

pub(crate) const SPACE: [u8; 16] = [7; 16];
pub(crate) const REPOSITORY: &str = "repository-one";
pub(crate) const OWNER: u8 = 1;
pub(crate) const READER: u8 = 2;
pub(crate) const REMOVED: u8 = 3;
const CREATED_AT: i64 = 1_700_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    Append,
    ReadAfterAppend,
    AfterReplace,
}

#[derive(Default)]
pub(crate) struct Relay {
    pub(crate) entries: Vec<(u64, SpaceHash)>,
    pub(crate) blobs: BTreeMap<SpaceHash, Vec<u8>>,
    pub(crate) reads: usize,
    pub(crate) flood: usize,
    lie: Option<(SpaceHash, Option<SpaceHash>)>,
    pub(crate) claims: Vec<QuotaClaim>,
    pub(crate) stop: Option<Stop>,
    pub(crate) full: bool,
    pub(crate) limit: Option<usize>,
    pub(crate) foreign: bool,
    pub(crate) answers_left: Option<usize>,
    pub(crate) loses_answer: bool,
    pub(crate) on_put: Option<Box<dyn FnOnce() + Send>>,
    pub(crate) shares_index: bool,
    pub(crate) index: BTreeMap<SpaceHash, SpaceHash>,
    pub(crate) index_calls: usize,
    pub(crate) index_full: bool,
}

impl Relay {
    pub(crate) fn stored(&self) -> usize {
        self.entries.iter().map(|(_, hash)| self.blobs[hash].len()).sum()
    }

    fn has_room(&self, added: usize) -> Result<()> {
        if self.limit.is_some_and(|limit| self.stored() + added > limit) {
            let reason = RelaySpaceError::Relay(RelayRefusal::StorageQuotaExceeded);
            return Err(Error::RelaySpace { reason });
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(crate) struct MemoryLog(Arc<Mutex<Relay>>);

fn blob_name(bytes: &[u8]) -> SpaceHash {
    let mut name = *RecordId::of(bytes).as_bytes();
    name.reverse();
    name
}

pub(crate) fn cut() -> Error {
    Error::RelaySpace { reason: RelaySpaceError::Relay(RelayRefusal::Internal) }
}

impl MemoryLog {
    pub(crate) fn with<T>(&self, work: impl FnOnce(&mut Relay) -> T) -> T {
        work(&mut self.0.lock().expect("relay"))
    }

    pub(crate) fn answer<T>(&self, work: impl FnOnce(&mut Relay) -> Result<T>) -> Result<T> {
        self.with(|relay| {
            let stops = relay.answers_left == Some(0);
            relay.answers_left = relay.answers_left.and_then(|left| left.checked_sub(1));
            if stops && !relay.loses_answer {
                return Err(cut());
            }
            let answer = work(relay)?;
            if stops { Err(cut()) } else { Ok(answer) }
        })
    }

    pub(crate) fn add(&self, bytes: &[u8]) -> SpaceHash {
        self.with(|relay| {
            let hash = blob_name(bytes);
            relay.blobs.insert(hash, bytes.to_vec());
            let next = relay.entries.last().map_or(1, |(seq, _)| seq + 1);
            relay.entries.push((next, hash));
            hash
        })
    }

    pub(crate) fn hashes(&self) -> Vec<SpaceHash> {
        self.with(|relay| relay.entries.iter().map(|(_, hash)| *hash).collect())
    }

    pub(crate) async fn overwrite(&self, seqs: &[u64]) {
        let stored = self.with(|relay| relay.blobs[&relay.entries[0].1].clone());
        self.swap(stored, seqs).await;
    }

    async fn swap(&self, entry: Vec<u8>, seqs: &[u64]) {
        let replacement = Replacement { entry, seqs: seqs.to_vec(), relies_on: Vec::new() };
        let replaced = self.clone().replace(space(), &replacement, QuotaClaim::Normal).await;
        replaced.expect("replaced");
    }

    pub(crate) fn arrange(&self, hashes: &[SpaceHash]) {
        self.with(|relay| relay.entries = (1..).zip(hashes.iter().copied()).collect());
    }
}

impl SpaceLog for MemoryLog {
    fn checks_relied_entries(&self) -> bool {
        true
    }

    fn shares_code_index(&self) -> bool {
        self.with(|relay| relay.shares_index)
    }

    fn index_put<'a>(
        &'a mut self,
        _: SpaceId,
        entries: &'a [(SpaceHash, SpaceHash)],
    ) -> RelayFuture<'a, ()> {
        let taken = self.with(|relay| {
            relay.index_calls += 1;
            if relay.index_full {
                let reason = RelaySpaceError::Relay(RelayRefusal::IndexFull);
                return Err(Error::RelaySpace { reason });
            }
            relay.index.extend(entries.iter().copied());
            Ok(())
        });
        Box::pin(async move { taken })
    }

    fn index_get<'a>(
        &'a mut self,
        _: SpaceId,
        ids: &'a [SpaceHash],
    ) -> RelayFuture<'a, Vec<(SpaceHash, SpaceHash)>> {
        let found = self.with(|relay| {
            relay.index_calls += 1;
            ids.iter().filter_map(|id| Some((*id, *relay.index.get(id)?))).collect()
        });
        Box::pin(async move { Ok(found) })
    }

    fn owns(&mut self, _: SpaceId) -> RelayFuture<'_, bool> {
        let owned = self.with(|relay| !relay.foreign);
        Box::pin(async move { Ok(owned) })
    }

    fn entries_after(&mut self, _: SpaceId, after: u64) -> RelayFuture<'_, Vec<(u64, SpaceHash)>> {
        let page = self.answer(|relay| {
            if relay.stop == Some(Stop::ReadAfterAppend) && !relay.claims.is_empty() {
                relay.stop = None;
                return Err(cut());
            }
            let lie = relay.lie;
            let told = |(seq, hash): (u64, SpaceHash)| match lie {
                Some((hidden, instead)) if hidden == hash => instead.map(|other| (seq, other)),
                _ => Some((seq, hash)),
            };
            let listed = relay.entries.iter().copied().filter(|(seq, _)| *seq > after);
            let page: Vec<_> = listed.filter_map(told).take(3).collect();
            let is_hidden = |hash: SpaceHash| lie.is_some_and(|(hidden, _)| hidden == hash);
            let hidden = relay.entries.iter().find(|(_, hash)| is_hidden(*hash));
            if page.last().map(|(seq, _)| seq) >= hidden.map(|(seq, _)| seq) {
                relay.lie = None;
            }
            Ok(page)
        });
        Box::pin(async move { page })
    }

    fn get(&mut self, _: SpaceId, hash: SpaceHash) -> RelayFuture<'_, Vec<u8>> {
        let bytes = self.answer(|relay| {
            relay.reads += 1;
            if let Some(left) = relay.flood.checked_sub(1) {
                relay.flood = left;
                let next = relay.entries.last().map_or(1, |(seq, _)| seq + 1);
                let noise = next.to_be_bytes();
                relay.blobs.insert(blob_name(&noise), noise.to_vec());
                relay.entries.push((next, blob_name(&noise)));
            }
            relay.blobs.get(&hash).cloned().ok_or_else(cut)
        });
        Box::pin(async move { bytes })
    }

    fn put<'a>(
        &'a mut self,
        _: SpaceId,
        bytes: &'a [u8],
        claim: QuotaClaim,
    ) -> RelayFuture<'a, SpaceHash> {
        if let Some(meanwhile) = self.with(|relay| relay.on_put.take()) {
            meanwhile();
        }
        let hash = blob_name(bytes);
        let stored = self.answer(|relay| {
            if relay.full && claim == QuotaClaim::Normal {
                let reason = RelaySpaceError::Relay(RelayRefusal::StorageQuotaExceeded);
                return Err(Error::RelaySpace { reason });
            }
            relay.has_room(bytes.len())?;
            relay.blobs.insert(hash, bytes.to_vec());
            Ok(hash)
        });
        Box::pin(async move { stored })
    }

    fn append(&mut self, _: SpaceId, hash: SpaceHash, claim: QuotaClaim) -> RelayFuture<'_, u64> {
        let appended = self.answer(|relay| {
            if relay.stop == Some(Stop::Append) {
                relay.stop = None;
                return Err(cut());
            }
            relay.claims.push(claim);
            let next = relay.entries.last().map_or(1, |(seq, _)| seq + 1);
            relay.entries.push((next, hash));
            Ok(next)
        });
        Box::pin(async move { appended })
    }

    fn replace<'a>(
        &'a mut self,
        _: SpaceId,
        Replacement { entry, seqs, relies_on }: &'a Replacement,
        _: QuotaClaim,
    ) -> RelayFuture<'a, u64> {
        if let Some(meanwhile) = self.with(|relay| relay.on_put.take()) {
            meanwhile();
        }
        let replaced = self.answer(|relay| {
            let listed = |(seq, _): &(u64, SpaceHash)| seqs.contains(seq);
            let gone: Vec<_> = relay.entries.iter().copied().filter(listed).collect();
            let relied = |(seq, _): &&(u64, SpaceHash)| relies_on.contains(seq);
            if gone.len() != seqs.len()
                || relay.entries.iter().filter(relied).count() != relies_on.len()
            {
                let reason = RelaySpaceError::Relay(RelayRefusal::InvalidSeqs);
                return Err(Error::RelaySpace { reason });
            }
            let freed: usize = gone.iter().map(|(_, hash)| relay.blobs[hash].len()).sum();
            relay.has_room(entry.len().saturating_sub(freed))?;
            let next = relay.entries.last().map_or(1, |(seq, _)| seq + 1);
            relay.entries.retain(|held| !gone.contains(held));
            for (_, hash) in &gone {
                relay.blobs.remove(hash);
            }
            relay.blobs.insert(blob_name(entry), entry.clone());
            relay.entries.push((next, blob_name(entry)));
            relay.full = false;
            if relay.stop == Some(Stop::AfterReplace) {
                relay.stop = None;
                return Err(cut());
            }
            Ok(next)
        });
        Box::pin(async move { replaced })
    }
}

pub(crate) fn space() -> SpaceId {
    SpaceId::from_bytes(SPACE)
}

pub(crate) fn identity(seed: u8) -> SpaceIdentity {
    let vault = memory_vault();
    vault.write(&[seed; 32]).expect("seed");
    let key = DeviceKey::load_existing(vault.as_ref()).expect("vault").expect("key");
    SpaceIdentity::of_device(&key).expect("identity")
}

pub(crate) fn document(root: char) -> DocumentIdentity {
    DocumentIdentity::new(&root.to_string().repeat(40), TeamDocumentKind::Threads, "main")
        .expect("document")
}

pub(crate) struct Team {
    pub(crate) log: MemoryLog,
    pub(crate) keys: SpaceKeys,
    records: Vec<Vec<u8>>,
}

impl Team {
    pub(crate) fn new() -> Self {
        let (keys, genesis) = SpaceKeys::create(space(), &identity(OWNER), "owner").expect("space");
        let mut team = Self { log: MemoryLog::default(), keys, records: Vec::new() };
        team.log.add(&genesis);
        team.records.push(genesis);
        let codes = [READER, REMOVED]
            .map(|seed| DeviceCode::new(&identity(seed), "device").expect("device code"));
        let pasted_at = team.keys.head();
        let seats = codes
            .iter()
            .map(|code| SpaceChange::Admit { code, seat: Seat::NewMember, pasted_at })
            .collect::<Vec<_>>();
        team.change(&seats);
        team
    }

    pub(crate) fn change(&mut self, changes: &[SpaceChange<'_>]) {
        let record = self.keys.propose(&identity(OWNER), changes).expect("record");
        self.keys.accept(&identity(OWNER), &record).expect("accepted");
        self.log.add(&record);
        self.records.push(record);
    }

    pub(crate) fn device(&self, seed: u8) -> Device {
        let directory = tempfile::tempdir().expect("directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
        let row = |record: &Vec<u8>| StoredSpaceEntry {
            hash: blob_name(record),
            size: 1,
            kind: StoredSpaceEntryKind::Epoch { record: record.clone() },
            document: None,
            author: *identity(OWNER).device_id().as_bytes(),
            spans: vec![],
            seen_at: 1,
            state: StoredSpaceEntryState::Merged,
        };
        let rows: Vec<_> = (1..).zip(self.records.iter().map(row)).collect();
        let stored = StoredSpace {
            genesis: *self.keys.genesis().as_bytes(),
            head: *self.keys.head().as_bytes(),
            seen: *self.keys.head().as_bytes(),
            role: self.keys.role_of(identity(seed).device_id()).expect("listed"),
            admin_work: None,
            unanswered_cuts: Vec::new(),
        };
        store::adopt_space(&store, &SPACE, &stored, &rows).expect("space");
        let device = Device { _directory: directory, store, seed, log: self.log.clone() };
        device.link('a', REPOSITORY);
        device
    }
}

pub(crate) struct Device {
    _directory: TempDir,
    pub(crate) store: Arc<SqlStore>,
    seed: u8,
    log: MemoryLog,
}

impl Device {
    fn link(&self, root: char, repository: &str) {
        let link = StoredSpaceLink { root: root.to_string().repeat(40), space: SPACE };
        store::link_space_repository(&self.store, repository, &link, None).expect("link");
    }

    fn replica(&self, document: &DocumentIdentity) -> TeamDocument<Threads> {
        let peer = store::fresh_team_document_peer().expect("peer");
        let replica = TeamDocument::<Threads>::new(peer).expect("replica");
        for update in store::list_team_changes(&self.store, &document.name()).expect("stored") {
            replica.merge(&update).expect("merge");
        }
        replica
    }

    pub(crate) fn write(&self, thread: &str) {
        self.write_to(&document('a'), thread);
    }

    fn write_to(&self, document: &DocumentIdentity, thread: &str) {
        let name = document.name();
        let claimed =
            store::claim_team_document(&self.store, &name, REPOSITORY, ForeignOwner::Keep);
        assert!(claimed.expect("claim"));
        let replica = self.replica(document);
        write_thread(&replica, thread);
        store::merge_team_snapshot(&self.store, &name, |_| replica.snapshot()).expect("saved");
        let stored = StoredSpaceDocument {
            name,
            root: document.root().to_owned(),
            scope: document.scope().to_owned(),
        };
        store::register_linked_document(&self.store, REPOSITORY, &stored).expect("registered");
    }

    pub(crate) fn threads(&self) -> Vec<String> {
        self.threads_of(&document('a'))
    }

    pub(crate) fn threads_of(&self, document: &DocumentIdentity) -> Vec<String> {
        let threads = self.replica(document).threads().expect("threads");
        threads.into_iter().map(|thread| thread.id).collect()
    }

    pub(crate) async fn connect(&self) -> SpaceReplica {
        let identity = Arc::new(identity(self.seed));
        SpaceReplica::open(Arc::clone(&self.store), identity, space()).await.expect("replica")
    }

    pub(crate) async fn pull(&self) -> PullOutcome {
        pull(&mut self.connect().await, &mut self.log.clone()).await.expect("pull")
    }

    pub(crate) async fn publish(&self) -> usize {
        self.try_publish().await.expect("publish")
    }

    async fn try_publish(&self) -> Result<usize> {
        let mut replica = self.connect().await;
        Ok(publish(&mut replica, &mut self.log.clone()).await?.published)
    }

    pub(crate) async fn make_room(&self) -> Result<PublishOutcome> {
        make_room(&mut self.connect().await, &mut self.log.clone()).await
    }

    pub(crate) fn state(&self, hash: SpaceHash) -> Option<StoredSpaceEntryState> {
        store::list_space_entries(&self.store, &SPACE)
            .expect("entries")
            .into_iter()
            .find(|(_, row)| row.hash == hash)
            .map(|(_, row)| row.state)
    }
}

pub(crate) fn write_thread(replica: &TeamDocument<Threads>, thread: &str) {
    let anchor = ReviewAnchor {
        file_path: "src.txt".to_owned(),
        side: DiffSide::New,
        line_start: 1,
        line_end: 1,
        base_oid: "a".repeat(40),
        head_oid: "a".repeat(40),
        context_hash: String::new(),
        target_hash: String::new(),
    };
    let meta = CommentMeta { created_at: CREATED_AT, kind: LocalReviewAuthor::Human };
    replica.open_thread(thread, &ThreadAnchor::kept(anchor)).expect("thread");
    replica.add_comment(thread, "comment", "author", "body", &meta).expect("comment");
}

fn entry_for(team: &Team, document: &DocumentIdentity, form: UpdateForm, thread: &str) -> Vec<u8> {
    let peer = store::fresh_team_document_peer().expect("peer");
    let replica = TeamDocument::<Threads>::new(peer).expect("replica");
    write_thread(&replica, thread);
    let payload = replica.all_updates().expect("updates");
    SpaceEntry::seal(&team.keys, &identity(OWNER), document, form, &payload).expect("sealed")
}

#[tokio::test]
async fn taking_the_space_version_keeps_the_own_copy_in_a_file() {
    let team = Team::new();
    let reader = team.device(READER);
    let identity_of_document = document('a');
    let name = identity_of_document.name();
    let version = |thread: &str| {
        let replica = TeamDocument::<Threads>::new(77).expect("replica");
        write_thread(&replica, thread);
        replica
    };
    let claimed = store::claim_team_document(&reader.store, &name, REPOSITORY, ForeignOwner::Keep);
    assert!(claimed.expect("claim"));
    let own = version("mine");
    store::merge_team_snapshot(&reader.store, &name, |_| own.snapshot()).expect("saved");
    let stored = StoredSpaceDocument {
        name: name.clone(),
        root: identity_of_document.root().to_owned(),
        scope: identity_of_document.scope().to_owned(),
    };
    store::register_linked_document(&reader.store, REPOSITORY, &stored).expect("registered");
    let publish_as = |seed: u8, thread: &str| {
        let payload = version(thread).all_updates().expect("updates");
        let signer = identity(seed);
        let form = UpdateForm::Difference;
        let sealed = SpaceEntry::seal(&team.keys, &signer, &identity_of_document, form, &payload);
        team.log.add(&sealed.expect("sealed"))
    };
    let hash = publish_as(OWNER, "theirs");
    let forked = publish_as(REMOVED, "forked");
    reader.pull().await;
    let refused = StoredSpaceEntryState::Rejected(SpaceRejection::ReusedOperation);
    assert_eq!(reader.state(hash), Some(refused));

    let mut replica = reader.connect().await;
    let mut log = team.log.clone();
    let taken = take_space_version(&mut replica, &mut log, name).await.expect("taken");
    assert_eq!(reader.threads(), ["theirs"]);
    assert_eq!(reader.state(hash), Some(StoredSpaceEntryState::Merged));
    assert_eq!(reader.state(forked), Some(refused));
    assert_eq!(taken.refused, [identity(REMOVED).device_id()]);
    let kept = TeamDocument::<Threads>::new(78).expect("replica");
    kept.merge(&std::fs::read(taken.copy).expect("copy")).expect("merged");
    let threads = kept.threads().expect("threads");
    assert_eq!(threads.into_iter().map(|thread| thread.id).collect::<Vec<_>>(), ["mine"]);
}

#[tokio::test]
async fn two_stores_converge_after_reorder_duplicate_and_a_dropped_entry() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    for thread in ["one", "two", "three"] {
        owner.write(thread);
        assert_eq!(owner.publish().await, 1);
    }
    let sent = team.log.hashes();
    let [genesis, admission, first, second, third] = sent[..] else { panic!("{sent:?}") };
    team.log.arrange(&[genesis, admission, third, second, first, first]);
    assert_eq!(reader.pull().await.merged, 3);
    assert_eq!(reader.threads(), owner.threads());

    let late = team.device(REMOVED);
    team.log.arrange(&[genesis, admission, first, third]);
    late.pull().await;
    assert_eq!(late.threads(), ["one"]);
    let full = owner.replica(&document('a')).all_updates().expect("updates");
    let form = UpdateForm::FullExport;
    let full = SpaceEntry::seal(&team.keys, &identity(OWNER), &document('a'), form, &full);
    team.log.add(&full.expect("full export"));
    late.pull().await;
    assert_eq!(late.threads(), owner.threads());
    reader.write("four");
    reader.publish().await;
    owner.pull().await;
    late.pull().await;
    assert_eq!(owner.threads(), reader.threads());
    assert_eq!(late.threads(), reader.threads());
}

#[tokio::test]
async fn a_stop_between_put_append_and_store_neither_loses_nor_repeats_an_entry() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    for (stop, thread, left) in [(Stop::Append, "one", 1), (Stop::ReadAfterAppend, "two", 0)] {
        owner.write(thread);
        team.log.with(|relay| {
            relay.claims.clear();
            relay.stop = Some(stop);
        });
        assert!(owner.try_publish().await.is_err());
        assert_eq!(team.log.with(|relay| relay.stop), None);
        assert_eq!(owner.publish().await, left);
        assert_eq!(owner.publish().await, 0);
        reader.pull().await;
        assert_eq!(reader.threads(), owner.threads());
    }
}

#[tokio::test]
async fn a_client_that_only_reads_sees_a_rewound_log_and_puts_back_missing_records() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    owner.write("one");
    owner.publish().await;
    reader.pull().await;
    let sent = team.log.hashes();
    let [genesis, admission, first] = sent[..] else { panic!("{sent:?}") };
    let other = entry_for(&team, &document('a'), UpdateForm::Difference, "two");
    team.log.arrange(&[genesis]);
    let second = team.log.add(&other);
    let third = team.log.add(&entry_for(&team, &document('a'), UpdateForm::Difference, "three"));
    let outcome = reader.pull().await;
    assert!(outcome.rewound);
    assert_eq!(reader.threads().len(), 3);
    assert_eq!(team.log.hashes(), [genesis, second, third, admission]);
    assert_eq!(team.log.with(|relay| relay.claims.last().copied()), Some(QuotaClaim::Normal));
    assert!(!reader.pull().await.rewound);
    assert_eq!(owner.publish().await, 1);
    assert_eq!(owner.threads().len(), 3);
    assert!(!team.log.hashes().contains(&first));
}

#[tokio::test]
async fn an_entry_of_a_removed_device_that_one_client_had_merged_reaches_the_others() {
    let mut team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let removed = team.device(REMOVED);
    owner.pull().await;
    removed.write("early");
    removed.publish().await;
    let [_, _, early] = team.log.hashes()[..] else { panic!("one entry expected") };
    reader.pull().await;
    let gone = identity(REMOVED).device_id();
    team.change(&[SpaceChange::RemoveDevice(gone)]);
    owner.pull().await;
    let changes = notices(&mut owner.connect().await).await.expect("notices");
    let [change] = &changes.changes[..] else { panic!("one change expected") };
    assert_eq!(change.removed[0].device_id, gone.to_hex());
    assert_eq!(
        owner.state(early),
        Some(StoredSpaceEntryState::Rejected(SpaceRejection::UnknownAuthor))
    );
    assert!(owner.threads().is_empty());
    reader.write("later");
    assert_eq!(reader.publish().await, 1);
    owner.pull().await;
    assert_eq!(owner.threads(), reader.threads());
    assert_eq!(owner.threads().len(), 2);
    assert_eq!(reader.publish().await, 0);
}

#[tokio::test]
async fn an_entry_for_a_document_outside_the_space_waits_until_its_repository_is_linked() {
    let team = Team::new();
    let reader = team.device(READER);
    let foreign = document('b');
    let hash = team.log.add(&entry_for(&team, &foreign, UpdateForm::Difference, "one"));
    assert_eq!(reader.pull().await.merged, 0);
    assert_eq!(reader.state(hash), Some(StoredSpaceEntryState::NotLinked));
    assert!(reader.threads_of(&foreign).is_empty());
    reader.link('b', "repository-two");
    assert_eq!(reader.pull().await.merged, 1);
    assert_eq!(reader.threads_of(&foreign), ["one"]);
}

#[tokio::test]
async fn an_entry_that_ended_the_app_twice_is_skipped() {
    let team = Team::new();
    let reader = team.device(READER);
    reader.pull().await;
    let entries = ["one", "two"].map(|thread| {
        team.log.add(&entry_for(&team, &document('a'), UpdateForm::Difference, thread))
    });
    for (seq, (hash, attempts)) in (3..).zip(entries.into_iter().zip([1, 2])) {
        let row = StoredSpaceEntry {
            hash,
            size: 1,
            kind: StoredSpaceEntryKind::Difference,
            document: Some(document('a').name()),
            author: *identity(OWNER).device_id().as_bytes(),
            spans: vec![],
            seen_at: 1,
            state: StoredSpaceEntryState::Attempting(attempts),
        };
        let page = SpaceLogPage { entries: vec![(seq, row)], ..SpaceLogPage::default() };
        store::commit_space_page(&reader.store, &SPACE, &page).expect("interrupted");
    }
    assert_eq!(reader.pull().await.merged, 1);
    assert_eq!(reader.threads(), ["one"]);
    assert_eq!(
        reader.state(entries[1]),
        Some(StoredSpaceEntryState::Rejected(SpaceRejection::Crashed))
    );
}

#[tokio::test]
async fn an_entry_that_another_process_merged_is_neither_crashed_nor_held() {
    let team = Team::new();
    let (owner, again) = (team.device(OWNER), team.device(OWNER));
    owner.write("one");
    owner.publish().await;
    let entries = store::list_space_entries(&owner.store, &SPACE).expect("entries");
    let (seq, merged) = entries.last().cloned().expect("published");
    let crashed = StoredSpaceEntryState::Rejected(SpaceRejection::Crashed);
    for row in [StoredSpaceEntry { state: crashed, ..merged.clone() }, merged.clone()] {
        let page = SpaceLogPage { entries: vec![(seq, row)], ..SpaceLogPage::default() };
        store::commit_space_page(&again.store, &SPACE, &page).expect("row");
    }
    assert_eq!(again.state(merged.hash), Some(StoredSpaceEntryState::Merged));
    again.write("two");
    assert_eq!(again.publish().await, 1);
}

#[tokio::test]
async fn a_document_that_changes_its_repository_during_a_publish_is_not_sent() {
    let team = Team::new();
    let owner = team.device(OWNER);
    let other = DocumentIdentity::new(document('a').root(), TeamDocumentKind::Threads, "other")
        .expect("document");
    let names = [document('a').name(), other.name()];
    owner.write("one");
    owner.write_to(&other, "two");
    let store = Arc::clone(&owner.store);
    let claim = move || {
        for name in &names {
            store::claim_team_document(&store, name, "repository-two", ForeignOwner::Replace)
                .expect("claim");
        }
    };
    team.log.with(|relay| relay.on_put = Some(Box::new(claim)));
    assert_eq!(owner.publish().await, 1);
}

#[tokio::test]
async fn a_record_that_the_list_left_out_or_replaced_once_is_read_later() {
    for replaced in [false, true] {
        let mut team = Team::new();
        let reader = team.device(READER);
        team.change(&[SpaceChange::RemoveDevice(identity(REMOVED).device_id())]);
        let sent = team.log.hashes();
        let record = sent[2];
        let owner = team.device(OWNER);
        owner.write("one");
        owner.publish().await;
        team.log.with(|relay| relay.lie = Some((record, replaced.then_some(sent[0]))));
        assert_eq!(reader.pull().await.rewound, replaced);
        assert_eq!(team.log.with(|relay| relay.lie), None);
        assert_eq!(reader.state(record), Some(StoredSpaceEntryState::Merged));
        assert_eq!(reader.threads(), ["one"]);
    }
}

#[tokio::test]
async fn a_snapshot_replaces_merged_entries_and_keeps_what_another_device_wrote_meanwhile() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    for thread in ["one", "two", "three"] {
        reader.write(thread);
        assert_eq!(reader.publish().await, 1);
    }
    assert_eq!(owner.publish().await, 0);
    assert_eq!(team.log.hashes().len(), 5);

    let entry = entry_for(&team, &document('a'), UpdateForm::Difference, "meanwhile");
    let log = team.log.clone();
    team.log.with(|relay| {
        relay.loses_answer = true;
        relay.on_put = Some(Box::new(move || {
            log.add(&entry);
        }));
    });
    for answers in 0.. {
        team.log.with(|relay| relay.answers_left = Some(answers));
        if owner.make_room().await.is_ok() {
            break;
        }
    }
    team.log.with(|relay| relay.answers_left = None);
    assert!(team.log.with(|relay| relay.on_put.is_none()));
    assert!(team.log.hashes().len() <= 4);
    assert_eq!(owner.threads().len(), 4);

    for device in [&reader, &team.device(REMOVED)] {
        let pulled = device.pull().await;
        assert!(!pulled.rewound);
        assert_eq!(pulled.unsaved_entries, 0);
        assert_eq!(device.threads(), owner.threads());
        assert_eq!(device.publish().await, 0);
    }
}

#[tokio::test]
async fn a_snapshot_that_leaves_out_an_entry_is_noticed_and_the_entry_is_sent_again() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    owner.write("one");
    owner.publish().await;
    reader.write("two");
    reader.publish().await;
    let forged = entry_for(&team, &document('a'), UpdateForm::FullExport, "three");
    team.log.swap(forged, &[3, 4]).await;

    assert_eq!(reader.pull().await.unsaved_entries, 2);
    assert_eq!(reader.publish().await, 1);
    let late = team.device(REMOVED);
    late.pull().await;
    assert_eq!(late.threads(), reader.threads());
    assert_eq!(late.threads().len(), 3);
}

#[tokio::test]
async fn an_entry_that_an_admin_removed_without_a_snapshot_is_noticed_and_sent_again() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    reader.write("two");
    reader.publish().await;
    owner.write("one");
    owner.publish().await;
    let mut replica = reader.connect().await;
    pull(&mut replica, &mut team.log.clone()).await.expect("pull");
    team.log.overwrite(&[3]).await;

    let pulled = pull(&mut replica, &mut team.log.clone()).await.expect("pull");
    assert_eq!(pulled.unsaved_entries, 1);
    assert_eq!(reader.publish().await, 1);
    let late = team.device(REMOVED);
    late.pull().await;
    assert_eq!(late.threads(), reader.threads());
    assert_eq!(late.threads().len(), 2);
}

#[tokio::test]
async fn blobs_that_nobody_can_read_are_removed_from_a_full_space() {
    let team = Team::new();
    let noise = [1, 2].map(|byte| team.log.add(&[byte; 4096]));
    let room = team.device(OWNER).make_room().await.expect("room");
    assert_eq!(room.replaced, noise.len());
    assert!(noise.iter().all(|hash| !team.log.hashes().contains(hash)));
    assert_eq!(team.device(READER).pull().await, PullOutcome::default());
}
