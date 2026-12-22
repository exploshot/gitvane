use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::memory_key_vault::memory_vault;
use shared_errors::{Error, RelayRefusal, RelaySpaceError, Result};
use shared_types::{DiffSide, LocalReviewAuthor, QuotaClaim, ReviewAnchor, SpaceRole};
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
use workspace_runtime::space_log::SpaceLog;
use workspace_runtime::space_replica::{PullOutcome, SpaceReplica};
use workspace_runtime::space_sync::{publish, pull};

const SPACE: [u8; 16] = [7; 16];
const REPOSITORY: &str = "repository-one";
const OWNER: u8 = 1;
const READER: u8 = 2;
const REMOVED: u8 = 3;
const CREATED_AT: i64 = 1_700_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Append,
    ReadAfterAppend,
}

#[derive(Default)]
struct Relay {
    entries: Vec<(u64, SpaceHash)>,
    blobs: BTreeMap<SpaceHash, Vec<u8>>,
    claims: Vec<QuotaClaim>,
    stop: Option<Stop>,
}

#[derive(Clone, Default)]
struct MemoryLog(Arc<Mutex<Relay>>);

fn cut() -> Error {
    Error::RelaySpace { reason: RelaySpaceError::Relay(RelayRefusal::Internal) }
}

impl MemoryLog {
    fn with<T>(&self, work: impl FnOnce(&mut Relay) -> T) -> T {
        work(&mut self.0.lock().expect("relay"))
    }

    fn add(&self, bytes: &[u8]) -> SpaceHash {
        self.with(|relay| {
            let hash = *RecordId::of(bytes).as_bytes();
            relay.blobs.insert(hash, bytes.to_vec());
            let next = relay.entries.last().map_or(1, |(seq, _)| seq + 1);
            relay.entries.push((next, hash));
            hash
        })
    }

    fn hashes(&self) -> Vec<SpaceHash> {
        self.with(|relay| relay.entries.iter().map(|(_, hash)| *hash).collect())
    }

    fn arrange(&self, hashes: &[SpaceHash]) {
        self.with(|relay| relay.entries = (1..).zip(hashes.iter().copied()).collect());
    }
}

impl SpaceLog for MemoryLog {
    fn entries_after(&mut self, _: SpaceId, after: u64) -> RelayFuture<'_, Vec<(u64, SpaceHash)>> {
        let page = self.with(|relay| {
            if relay.stop == Some(Stop::ReadAfterAppend) && !relay.claims.is_empty() {
                relay.stop = None;
                return Err(cut());
            }
            Ok(relay.entries.iter().copied().filter(|(seq, _)| *seq > after).take(3).collect())
        });
        Box::pin(async move { page })
    }

    fn get(&mut self, _: SpaceId, hash: SpaceHash) -> RelayFuture<'_, Vec<u8>> {
        let bytes = self.with(|relay| relay.blobs.get(&hash).cloned()).ok_or_else(cut);
        Box::pin(async move { bytes })
    }

    fn put<'a>(
        &'a mut self,
        _: SpaceId,
        bytes: &'a [u8],
        _: QuotaClaim,
    ) -> RelayFuture<'a, SpaceHash> {
        let hash = *RecordId::of(bytes).as_bytes();
        self.with(|relay| relay.blobs.insert(hash, bytes.to_vec()));
        Box::pin(async move { Ok(hash) })
    }

    fn append(&mut self, _: SpaceId, hash: SpaceHash, claim: QuotaClaim) -> RelayFuture<'_, u64> {
        let appended = self.with(|relay| {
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
}

fn space() -> SpaceId {
    SpaceId::from_bytes(SPACE)
}

fn identity(seed: u8) -> SpaceIdentity {
    let vault = memory_vault();
    vault.write(&[seed; 32]).expect("seed");
    let key = DeviceKey::load_existing(vault.as_ref()).expect("vault").expect("key");
    SpaceIdentity::of_device(&key).expect("identity")
}

fn document(root: char) -> DocumentIdentity {
    DocumentIdentity::new(&root.to_string().repeat(40), TeamDocumentKind::Threads, "main")
        .expect("document")
}

struct Team {
    log: MemoryLog,
    keys: SpaceKeys,
    records: Vec<Vec<u8>>,
}

impl Team {
    fn new() -> Self {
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

    fn change(&mut self, changes: &[SpaceChange<'_>]) {
        let record = self.keys.propose(&identity(OWNER), changes).expect("record");
        self.keys.accept(&identity(OWNER), &record).expect("accepted");
        self.log.add(&record);
        self.records.push(record);
    }

    fn device(&self, seed: u8) -> Device {
        let directory = tempfile::tempdir().expect("directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
        let row = |record: &Vec<u8>| StoredSpaceEntry {
            hash: *RecordId::of(record).as_bytes(),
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
            role: if seed == OWNER { SpaceRole::Admin } else { SpaceRole::Writer },
            admin_work: None,
        };
        store::adopt_space(&store, &SPACE, &stored, &rows).expect("space");
        let device = Device { _directory: directory, store, seed, log: self.log.clone() };
        device.link('a', REPOSITORY);
        device
    }
}

struct Device {
    _directory: TempDir,
    store: Arc<SqlStore>,
    seed: u8,
    log: MemoryLog,
}

impl Device {
    fn link(&self, root: char, repository: &str) {
        let link = StoredSpaceLink { root: root.to_string().repeat(40), space: SPACE };
        store::link_space_repository(&self.store, repository, &link).expect("link");
    }

    fn replica(&self, document: &DocumentIdentity) -> TeamDocument<Threads> {
        let peer = store::fresh_team_document_peer().expect("peer");
        let replica = TeamDocument::<Threads>::new(peer).expect("replica");
        for update in store::list_team_changes(&self.store, &document.name()).expect("stored") {
            replica.merge(&update).expect("merge");
        }
        replica
    }

    fn write(&self, thread: &str) {
        let document = document('a');
        let name = document.name();
        let claimed =
            store::claim_team_document(&self.store, &name, REPOSITORY, ForeignOwner::Keep);
        assert!(claimed.expect("claim"));
        let replica = self.replica(&document);
        write_thread(&replica, thread);
        store::merge_team_snapshot(&self.store, &name, |_| replica.snapshot()).expect("saved");
        let stored = StoredSpaceDocument {
            name,
            root: document.root().to_owned(),
            scope: document.scope().to_owned(),
        };
        store::register_linked_document(&self.store, REPOSITORY, &stored).expect("registered");
    }

    fn threads(&self) -> Vec<String> {
        self.threads_of(&document('a'))
    }

    fn threads_of(&self, document: &DocumentIdentity) -> Vec<String> {
        let threads = self.replica(document).threads().expect("threads");
        threads.into_iter().map(|thread| thread.id).collect()
    }

    async fn connect(&self) -> SpaceReplica {
        let identity = Arc::new(identity(self.seed));
        SpaceReplica::open(Arc::clone(&self.store), identity, space()).await.expect("replica")
    }

    async fn pull(&self) -> PullOutcome {
        pull(&mut self.connect().await, &mut self.log.clone()).await.expect("pull")
    }

    async fn publish(&self) -> usize {
        self.try_publish().await.expect("publish")
    }

    async fn try_publish(&self) -> Result<usize> {
        let mut replica = self.connect().await;
        Ok(publish(&mut replica, &mut self.log.clone()).await?.published)
    }

    fn state(&self, hash: SpaceHash) -> Option<StoredSpaceEntryState> {
        store::list_space_entries(&self.store, &SPACE)
            .expect("entries")
            .into_iter()
            .find(|(_, row)| row.hash == hash)
            .map(|(_, row)| row.state)
    }
}

fn write_thread(replica: &TeamDocument<Threads>, thread: &str) {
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
    let outcome = owner.pull().await;
    let [record] = &outcome.accepted_records[..] else { panic!("one record expected") };
    assert_eq!(record.removed_devices[0].device_id, gone.to_hex());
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
