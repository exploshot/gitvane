use std::path::PathBuf;
use std::sync::Arc;

use agents::{LeaseService, SystemLeaseClock};
use git_fixtures::commit_blobs;
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{DiffSide, ReviewAnchor};
use store::{GenerationStep, SqlStore, StoredGeneration};
use team_docs::{
    DeviceCode, DeviceKey, DocumentIdentity, KeyVault, REVIEW_ROTATION_BYTES, RecordId,
    ReviewCarry, Seat, SignedUpdate, SpaceChange, SpaceEntry, TeamDocument, TeamDocumentKind,
    ThreadAnchor, Threads, UpdateForm, carry_review, encode_hex,
};
use workspace_runtime::branch_review::BranchReview;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::team_document_sync::PeerDocumentReplica;
use workspace_runtime::team_identity::{trust_scope, trust_scope_at};

use crate::memory_key_vault::memory_vault;
use crate::space_sync::{OWNER, READER, REPOSITORY, Team, document, identity, space, write_thread};

const BUSY: &str = "busy";
const FORGED: &str = "forged";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const OLD_HEAD: &str = "b";
const SECOND_ADMIN: u8 = 4;

fn noise(seed: usize) -> String {
    let part = |part: usize| [seed.to_be_bytes(), part.to_be_bytes()].concat();
    (0..256).map(|index| encode_hex(RecordId::of(&part(index)).as_bytes())).collect()
}

fn noisy_anchor(seed: usize) -> ThreadAnchor {
    ThreadAnchor::kept(ReviewAnchor {
        file_path: noise(seed),
        side: DiffSide::New,
        line_start: 1,
        line_end: 1,
        base_oid: OLD_HEAD.repeat(40),
        head_oid: OLD_HEAD.repeat(40),
        context_hash: String::new(),
        target_hash: String::new(),
    })
}

fn stored(store: &SqlStore, name: &str) -> TeamDocument<Threads> {
    let peer = store::fresh_team_document_peer().expect("peer");
    let replica = TeamDocument::<Threads>::replica(name, peer).expect("replica");
    for update in store::list_team_changes(store, name).expect("stored") {
        replica.merge(&update).expect("merge");
    }
    replica
}

fn size(store: &SqlStore, name: &str) -> usize {
    store::list_team_changes(store, name).expect("stored").iter().map(Vec::len).sum()
}

fn overgrow(store: &SqlStore, name: &str) {
    let replica = stored(store, name);
    write_thread(&replica, BUSY);
    let mut written = 0;
    while replica.snapshot().expect("snapshot").len() <= REVIEW_ROTATION_BYTES / 4 * 5 {
        for seed in written..written + 32 {
            replica.add_thread_anchor(BUSY, &noisy_anchor(seed)).expect("anchor");
        }
        written += 32;
    }
    let old = OLD_HEAD.repeat(40);
    let pruned = replica.prune_thread_anchors(BUSY, |head| Ok(head == old)).expect("pruned");
    assert_eq!(pruned, written);
    store::merge_team_snapshot(store, name, |_| replica.snapshot()).expect("saved");
    assert!(size(store, name) >= REVIEW_ROTATION_BYTES);
}

fn is_resolved(store: &SqlStore, name: &str, id: &str) -> bool {
    let threads = stored(store, name).threads().expect("threads");
    threads.iter().find(|thread| thread.id == id).expect("thread").resolved
}

fn resolve(store: &SqlStore, name: &str, id: &str, resolved: bool) {
    let replica = stored(store, name);
    replica.set_resolved(id, resolved).expect("resolved");
    store::merge_team_snapshot(store, name, |_| replica.snapshot()).expect("saved");
}

fn copy(generation: &str, earlier: &[Vec<u8>], later: &[Vec<u8>]) -> Result<Option<Vec<u8>>> {
    let carry = ReviewCarry { generation, mover: None, earlier, later, arrived: &[] };
    carry_review(TeamDocumentKind::Threads, &carry)
}

fn opened(base: &DocumentIdentity, next: &DocumentIdentity) -> StoredGeneration {
    StoredGeneration {
        base: base.name(),
        root: base.root().to_owned(),
        scope: next.scope().to_owned(),
        next: next.name(),
        number: 1,
        rotated_at_ms: 0,
        moved: Default::default(),
        retired: false,
        copied: None,
    }
}

fn open(store: &SqlStore, base: &DocumentIdentity, next: &DocumentIdentity) {
    let step = GenerationStep {
        repository: REPOSITORY,
        opened: Some(opened(base, next)),
        moved: Default::default(),
        expected: None,
        now_ms: 0,
    };
    store::advance_generation(store, &base.name(), &step, copy).expect("opened");
}

fn generation(store: &SqlStore, name: &str) -> Option<StoredGeneration> {
    store::team_document_generations(store).expect("generations").remove(name)
}

struct Peer {
    root: tempfile::TempDir,
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    admission: Arc<RepositoryAdmission>,
    path: PathBuf,
    replica: PeerDocumentReplica,
    document: DocumentIdentity,
}

impl Peer {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("directory");
        let path = root.path().join("repository");
        let repository = git2::Repository::init(&path).expect("repository");
        let files = [("src.txt", "one\ntwo\n")];
        let commit = commit_blobs(&repository, Some("refs/heads/main"), None, &files, "fixture");
        repository.set_head("refs/heads/main").expect("head");
        let path = path.canonicalize().expect("canonical");
        let scope = Arc::new(RepositoryScope::default());
        let granted = repository_identity_from_directory(&path).expect("identity");
        scope.grant_repository_identity(granted, &path, GrantSource::UserDialog).expect("grant");
        let admission = Arc::new(scope.admit(&path).expect("admission"));
        let leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).expect("leases"));
        let gate = Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
        let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
        let vault = memory_vault();
        let data = root.path().join("data");
        let held = Arc::clone(&admission);
        let replica =
            PeerDocumentReplica::open(scope, held, scheduler, gate, data.clone(), vault.as_ref());
        let replica = replica.expect("replica");
        let store = Arc::new(store::open_peer_sql_store(&data).expect("store"));
        let root_commit = commit.to_string();
        let document = DocumentIdentity::new(&root_commit, TeamDocumentKind::Threads, "main");
        let document = document.expect("document");
        Self { root, store, vault, admission, path, replica, document }
    }

    fn trust(&self, others: &[&Peer]) {
        let scope = trust_scope(&self.store, self.admission.common()).expect("scope");
        for other in others {
            let device = other.replica.key().device_id().to_hex();
            store::trust_device(&self.store, &scope, &device).expect("trusted");
        }
    }

    fn first(&self) -> String {
        self.document.name()
    }

    fn later(&self, number: u32) -> String {
        let next =
            DocumentIdentity::review_generation(self.document.root(), &self.first(), number, None);
        next.expect("generation").name()
    }

    async fn comment(&self, line: u64, body: &str) {
        let vault = Arc::clone(&self.vault);
        let review = BranchReview::open(Arc::clone(&self.store), vault, &self.admission, "main");
        review.expect("review").open_thread("src.txt", line, body).await.expect("thread");
    }

    fn bodies(&self, name: &str) -> Vec<String> {
        let threads = stored(&self.store, name).threads().expect("threads");
        let comments = threads.into_iter().flat_map(|thread| thread.comments);
        let mut bodies: Vec<String> = comments.map(|comment| comment.body).collect();
        bodies.sort();
        bodies
    }

    async fn receive(
        &self,
        from: &DeviceKey,
        name: &str,
        update: Option<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let device = from.device_id();
        Ok(self.replica.converge(name.to_owned(), device, update).await?.snapshot)
    }

    async fn sync(&self, other: &Peer, name: &str) -> Result<()> {
        let own = self.receive(other.replica.key(), name, None).await?;
        other.receive(self.replica.key(), name, None).await?;
        let answer = other.receive(self.replica.key(), name, Some(own)).await?;
        self.receive(other.replica.key(), name, Some(answer)).await.map(|_| ())
    }
}

fn retired<T>(answer: Result<T>) -> bool {
    let retired = TeamDocumentRejection::GenerationRetired;
    matches!(answer, Err(Error::TeamDocument { reason }) if reason == retired)
}

#[tokio::test]
async fn devices_that_rotate_at_once_keep_every_comment_once_and_then_free_the_history() {
    let (one, two) = (Peer::new(), Peer::new());
    one.trust(&[&two]);
    two.trust(&[&one]);
    let (first, next) = (one.first(), one.later(1));
    assert_eq!(first, two.first());
    one.comment(1, "shared").await;
    overgrow(&one.store, &first);
    one.sync(&two, &first).await.expect("synced");
    for peer in [&one, &two] {
        let opened = generation(&peer.store, &first).expect("rotated");
        assert_eq!((opened.next, opened.retired), (next.clone(), false));
        assert_eq!(peer.bodies(&next), ["body", "shared"]);
    }

    one.comment(1, "from one").await;
    two.comment(2, "from two").await;
    one.sync(&two, &next).await.expect("synced");
    for peer in [&one, &two] {
        assert_eq!(peer.bodies(&next), ["body", "from one", "from two", "shared"]);
        assert!(generation(&peer.store, &first).expect("generation").retired);
        assert_eq!(size(&peer.store, &first), 0);
        assert!(size(&peer.store, &next) < REVIEW_ROTATION_BYTES / 2);
    }
    assert!(retired(one.sync(&two, &first).await));

    let late = stored(&one.store, &next);
    write_thread(&late, "written before a stop");
    store::merge_team_snapshot(&one.store, &first, |_| late.snapshot()).expect("saved");
    let reopened = store::open_peer_sql_store(&one.root.path().join("data")).expect("reopened");
    assert!(size(&reopened, &first) > 0);
    assert!(retired(one.sync(&two, &first).await));
    assert_eq!(size(&reopened, &first), 0);
    assert_eq!(one.bodies(&next), ["body", "body", "from one", "from two", "shared"]);
}

#[tokio::test]
async fn edits_of_a_device_that_missed_the_move_arrive_once() {
    let (one, two, away) = (Peer::new(), Peer::new(), Peer::new());
    one.trust(&[&two, &away]);
    two.trust(&[&one, &away]);
    away.trust(&[&one, &two]);
    let (first, next) = (one.first(), one.later(1));
    away.comment(1, "offline").await;
    one.comment(1, "seen").await;
    overgrow(&one.store, &first);
    one.sync(&two, &first).await.expect("synced");
    one.sync(&two, &next).await.expect("synced");
    assert!(!generation(&one.store, &first).expect("generation").retired);
    assert_eq!(one.bodies(&next), ["body", "seen"]);

    for _ in 0..2 {
        away.sync(&one, &first).await.expect("synced");
        assert_eq!(one.bodies(&next), ["body", "offline", "seen"]);
    }
    away.sync(&one, &next).await.expect("synced");
    assert!(generation(&one.store, &first).expect("generation").retired);
    assert_eq!(size(&one.store, &first), 0);
    for peer in [&one, &away] {
        assert_eq!(peer.bodies(&next), ["body", "offline", "seen"]);
    }
}

#[tokio::test]
async fn crafted_updates_open_and_delete_no_generation() {
    let (one, two, stranger) = (Peer::new(), Peer::new(), Peer::new());
    one.trust(&[&two]);
    let (first, next) = (one.first(), one.later(1));
    one.comment(1, "kept").await;
    let sealed = |key: &DeviceKey, name: &str, thread: Option<&str>| {
        let replica = TeamDocument::<Threads>::named(name, 7).expect("replica");
        if let Some(thread) = thread {
            write_thread(&replica, thread);
        }
        let payload = replica.snapshot().expect("snapshot");
        Some(SignedUpdate::seal(key, name, &payload).expect("sealed"))
    };
    let far = one.later(9);
    let crafted = [
        (&next, sealed(stranger.replica.key(), &next, Some(FORGED))),
        (&next, sealed(two.replica.key(), &next, None)),
        (&next, sealed(two.replica.key(), &first, Some(FORGED))),
        (&far, sealed(two.replica.key(), &far, Some(FORGED))),
    ];
    for (name, update) in crafted {
        assert!(one.receive(two.replica.key(), name, update).await.is_err());
        assert_eq!(generation(&one.store, &first), None);
        assert_eq!(size(&one.store, name), 0);
    }

    overgrow(&one.store, &first);
    let ordinary = sealed(two.replica.key(), &first, Some("ordinary"));
    one.receive(two.replica.key(), &first, ordinary).await.expect("synced");
    let empty = sealed(two.replica.key(), &next, None);
    one.receive(two.replica.key(), &next, empty).await.expect("synced");
    let opened = generation(&one.store, &first).expect("rotated");
    let sender = two.replica.key().device_id().to_hex();
    assert!(!opened.moved.contains(&sender) && !opened.retired);
    assert_eq!(one.bodies(&first), ["body", "body", "kept"]);
    assert_eq!(one.bodies(&next), ["body", "body", "kept"]);
}

#[tokio::test]
async fn an_interrupted_move_loses_nothing_and_the_history_goes_only_after_the_term() {
    let peer = Peer::new();
    let (first, next) = (peer.first(), peer.later(1));
    peer.comment(1, "kept").await;
    let repository = trust_scope_at(&peer.store, peer.path.to_str().expect("path")).expect("scope");
    let later = DocumentIdentity::review_generation(peer.document.root(), &first, 1, None);
    let opened = opened(&peer.document, &later.expect("generation"));
    let expected = ["silent".to_owned()].into();
    let step = |opened: Option<StoredGeneration>, now_ms: i64| GenerationStep {
        repository: &repository,
        opened,
        moved: Default::default(),
        expected: Some(&expected),
        now_ms,
    };
    let stopped = store::advance_generation(
        &peer.store,
        &first,
        &step(Some(opened.clone()), 0),
        |_, _, _| Err(Error::TeamDocument { reason: TeamDocumentRejection::Encode }),
    );
    assert!(stopped.is_err());
    let reopened = store::open_peer_sql_store(&peer.root.path().join("data")).expect("reopened");
    assert_eq!(generation(&reopened, &first), None);
    assert_eq!(size(&reopened, &next), 0);
    assert_eq!(peer.bodies(&first), ["kept"]);

    for (opened, now_ms, retired) in
        [(Some(opened), 0, false), (None, 90 * DAY_MS - 1, false), (None, 90 * DAY_MS, true)]
    {
        let held = store::advance_generation(&reopened, &first, &step(opened, now_ms), copy);
        assert_eq!(held.expect("advanced").expect("generation").retired, retired);
        assert_eq!(size(&reopened, &first) == 0, retired);
        assert_eq!(peer.bodies(&next), ["kept"]);
    }
}

#[tokio::test]
async fn only_an_admin_moves_a_space_review_and_late_edits_follow() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let review = document('a');
    let next = DocumentIdentity::review_generation(review.root(), &review.name(), 1, Some(space()));
    let next = next.expect("generation");
    reader.write("early");
    overgrow(&reader.store, &review.name());
    let forged = TeamDocument::<Threads>::named(&next.name(), 5).expect("replica");
    write_thread(&forged, FORGED);
    let forged = forged.all_updates().expect("updates");
    let form = UpdateForm::Difference;
    let forged = SpaceEntry::seal(&team.keys, &identity(READER), &next, form, &forged);
    team.log.add(&forged.expect("sealed"));
    reader.publish().await;
    assert_eq!(generation(&reader.store, &review.name()), None);

    owner.pull().await;
    assert_eq!(generation(&owner.store, &review.name()), None);
    owner.publish().await;
    let opened = generation(&owner.store, &review.name()).expect("rotated");
    assert_eq!((opened.next, opened.retired), (next.name(), false));

    reader.write("late");
    reader.pull().await;
    reader.publish().await;
    owner.pull().await;
    for device in [&reader, &owner] {
        assert_eq!(device.threads_of(&next), [BUSY, "early", FORGED, "late"]);
    }
}

#[tokio::test]
async fn a_withdrawn_generation_brings_no_resolve_back_into_the_space() {
    const EARLY: &str = "early";
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let review = document('a');
    let base = review.name();
    let later = |place| {
        DocumentIdentity::review_generation(review.root(), &base, 1, place).expect("generation")
    };
    let (outside, shared) = (later(None), later(Some(space())));
    assert_ne!(outside.name(), shared.name());

    reader.write(EARLY);
    resolve(&reader.store, &base, EARLY, true);
    open(&reader.store, &review, &outside);
    assert!(is_resolved(&reader.store, &outside.name(), EARLY));
    resolve(&reader.store, &outside.name(), EARLY, false);

    reader.publish().await;
    assert_eq!(generation(&reader.store, &base), None);
    assert_eq!(size(&reader.store, &outside.name()), 0);
    assert!(!is_resolved(&reader.store, &base, EARLY));

    owner.pull().await;
    owner.write("late");
    overgrow(&owner.store, &base);
    owner.publish().await;
    reader.pull().await;
    reader.publish().await;
    for device in [&owner, &reader] {
        let held = generation(&device.store, &base).expect("rotated");
        assert_eq!(held.next, shared.name());
        assert_eq!(device.threads_of(&shared), [BUSY, EARLY, "late"]);
        assert!(!is_resolved(&device.store, &shared.name(), EARLY));
    }
}

#[tokio::test]
async fn a_generation_outlives_the_admin_who_started_it() {
    let mut team = Team::new();
    let code = DeviceCode::new(&identity(SECOND_ADMIN), "second").expect("device code");
    let seat = Seat::SameMemberAs(identity(OWNER).device_id());
    let pasted_at = team.keys.head();
    team.change(&[SpaceChange::Admit { code: &code, seat, pasted_at }]);
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let second = team.device(SECOND_ADMIN);
    let review = document('a');
    let base = review.name();
    let next = DocumentIdentity::review_generation(review.root(), &base, 1, Some(space()));
    let next = next.expect("generation");

    reader.write("early");
    reader.publish().await;
    owner.pull().await;
    second.pull().await;
    open(&second.store, &review, &next);
    second.publish().await;
    reader.pull().await;
    reader.publish().await;
    assert_eq!(generation(&reader.store, &base).expect("moved").next, next.name());
    owner.pull().await;
    assert_eq!(generation(&owner.store, &base), None);

    team.change(&[SpaceChange::RemoveDevice(identity(SECOND_ADMIN).device_id())]);
    owner.write("late");
    owner.pull().await;
    owner.publish().await;
    reader.pull().await;
    reader.publish().await;
    owner.pull().await;
    for device in [&owner, &reader] {
        assert_eq!(generation(&device.store, &base).expect("moved").next, next.name());
        assert_eq!(device.threads_of(&next), ["early", "late"]);
    }
}

#[test]
fn forgetting_the_generation_copy_forces_the_next_sync_to_copy_again() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_peer_sql_store(directory.path()).expect("store");
    let review = document('a');
    let base = review.name();
    let next = DocumentIdentity::review_generation(review.root(), &base, 1, None).expect("next");
    open(&store, &review, &next);
    assert!(generation(&store, &base).expect("generation").copied.is_some());

    let step = GenerationStep {
        repository: REPOSITORY,
        opened: None,
        moved: Default::default(),
        expected: None,
        now_ms: 0,
    };
    let mut carried = 0;
    store::advance_generation(&store, &base, &step, |generation, earlier, later| {
        carried += 1;
        copy(generation, earlier, later)
    })
    .expect("advanced");
    assert_eq!(carried, 0);

    store::forget_generation_copy(&store, &base).expect("forgotten");
    assert!(generation(&store, &base).expect("generation").copied.is_none());
    store::advance_generation(&store, &base, &step, |generation, earlier, later| {
        carried += 1;
        copy(generation, earlier, later)
    })
    .expect("advanced again");
    assert_eq!(carried, 1);
}
