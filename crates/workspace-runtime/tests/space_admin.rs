use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agents::{LeaseService, SystemLeaseClock};
use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use git_fixtures::commit_blobs;
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::{QuotaClaim, SpaceRole};
use store::{
    DurableGrantee, SpaceRejection, SqlStore, StoredSpace, StoredSpaceChange, StoredSpaceEntryState,
};
use team_docs::{
    AdmissionCode, DeviceCode, DeviceId, DeviceKey, DocumentIdentity, RecordId, RecoveryKey, Seat,
    SpaceChange, SpaceEntry, SpaceId, SpaceIdentity, SpaceKeys, TeamDocument, TeamDocumentKind,
    Threads, UpdateForm, Zeroizing,
};
use workspace_runtime::branch_review::BranchReview;
use workspace_runtime::gitvane_account::RelayFuture;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::space_admin::{
    AccessCut, Removal, SpaceAccount, admit, confirm, create, drop_removed_trust, join, notices,
    paste, recover, recovery_key, remove, removed_trusted, resume, set_recovery, unlock,
};
use workspace_runtime::space_link::link;
use workspace_runtime::space_replica::SpaceReplica;
use workspace_runtime::space_sync::{publish, pull};
use workspace_runtime::team_document_sync::{TeamDocumentReplica, TeamDocumentSyncRequest};
use workspace_runtime::team_identity::{trust_scope, trust_scope_at};
use workspace_runtime::transport::{
    TransportOperation, TransportRequest, execute_guarded_transport,
};

use crate::memory_key_vault::memory_vault;
use crate::space_sync::{
    MemoryLog, OWNER, READER, REMOVED, REPOSITORY, SPACE, Team, cut, document, identity, space,
    write_thread,
};

const ORIGIN: &str = "https://relay.example";
const INVITE: &str = "invite";
const SECOND: u8 = 4;
const NEW: u8 = 5;
const DATA: &str = "data";
const REPOSITORY_ID_FILE: &str = "gitvane-repository-id";
const TEAM_REFS: &str = "refs/gitvane/team/*";

#[derive(Clone)]
struct Account {
    log: MemoryLog,
    cuts: Arc<Mutex<Vec<(AccessCut, usize)>>>,
    silent: Vec<AccessCut>,
}

impl Account {
    fn new(log: &MemoryLog) -> Self {
        Self { log: log.clone(), cuts: Arc::default(), silent: Vec::new() }
    }
}

impl SpaceAccount for Account {
    fn origin(&self) -> &str {
        ORIGIN
    }

    fn create_space(&mut self) -> RelayFuture<'_, SpaceId> {
        Box::pin(async { Ok(space()) })
    }

    fn create_invite(&mut self, _: SpaceId) -> RelayFuture<'_, Zeroizing<String>> {
        Box::pin(async { Ok(Zeroizing::new(INVITE.to_owned())) })
    }

    fn accept_invite<'a>(&'a mut self, invite: &'a str) -> RelayFuture<'a, SpaceId> {
        assert_eq!(invite, INVITE);
        Box::pin(async { Ok(space()) })
    }

    fn cut_access<'a>(&'a mut self, _: SpaceId, access: &'a AccessCut) -> RelayFuture<'a, ()> {
        let entries = self.log.hashes().len();
        self.cuts.lock().expect("cuts").push((access.clone(), entries));
        let silent = self.silent.contains(access);
        let answer = self.log.answer(|_| if silent { Err(cut()) } else { Ok(()) });
        Box::pin(async move { answer })
    }
}

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_owned(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}

fn blobs(log: &MemoryLog) -> Vec<Vec<u8>> {
    log.with(|relay| relay.entries.iter().map(|(_, hash)| relay.blobs[hash].clone()).collect())
}

fn listed(log: &MemoryLog) -> Vec<(String, SpaceRole)> {
    let blobs = blobs(log);
    let blobs: Vec<&[u8]> = blobs.iter().map(Vec::as_slice).collect();
    let keys = SpaceKeys::followed(space(), &identity(OWNER), RecordId::of(blobs[0]), &blobs);
    let devices = keys.expect("space").status().devices;
    devices.into_iter().map(|device| (device.device_id, device.role)).collect()
}

async fn removal_stopped_after(answers: usize, loses_answer: bool) -> bool {
    let team = Team::new();
    let gone = identity(REMOVED).device_id();
    let (owner, removed) = (team.device(OWNER), team.device(REMOVED));
    removed.write("early");
    removed.publish().await;
    store::trust_device(&owner.store, REPOSITORY, &gone.to_hex()).expect("trusted");
    let before = team.log.hashes().len();
    team.log.with(|relay| {
        relay.claims.clear();
        relay.full = true;
        relay.loses_answer = loses_answer;
        relay.answers_left = Some(answers);
    });
    let mut account = Account::new(&team.log);
    let mut log = team.log.clone();
    let mut replica = owner.connect().await;
    let outcome = remove(&mut replica, &mut account, &mut log, Removal::MemberOf(gone)).await;
    let stopped = team.log.with(|relay| relay.answers_left.take()).is_none();
    match outcome {
        Ok(outcome) if outcome.access_pending.is_none() => assert!(!stopped),
        _ => {
            resume(&mut owner.connect().await, &mut account, &mut log).await.expect("resumed");
        }
    }
    assert_eq!(account.cuts.lock().expect("cuts")[0].1, before);
    assert_eq!(team.log.hashes().len(), before + 2);
    assert_eq!(team.log.with(|relay| relay.claims.clone()), [QuotaClaim::OwnerReserve; 2]);
    assert!(listed(&team.log).iter().all(|(device, _)| *device != gone.to_hex()));
    assert!(store::list_trusted_devices(&owner.store, REPOSITORY).expect("trusted").is_empty());
    let stored = store::get_space(&owner.store, &SPACE).expect("get").expect("stored");
    assert_eq!(stored.space.admin_work, None);
    stopped
}

#[tokio::test]
async fn a_removal_is_finished_after_a_stop_at_any_step_even_with_a_full_quota() {
    for loses_answer in [false, true] {
        let mut steps = 0;
        while removal_stopped_after(steps, loses_answer).await {
            steps += 1;
        }
        assert!(steps > 6, "{steps}");
    }
}

#[tokio::test]
async fn manual_trust_is_dropped_only_for_a_removed_device() {
    let team = Team::new();
    let (gone, kept) = (identity(REMOVED).device_id(), identity(READER).device_id());
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    for device in [gone, kept] {
        store::trust_device(&reader.store, REPOSITORY, &device.to_hex()).expect("trusted");
    }
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let mut replica = owner.connect().await;
    remove(&mut replica, &mut account, &mut log, Removal::Device(gone)).await.expect("removed");
    reader.pull().await;

    let mut replica = reader.connect().await;
    let offered = removed_trusted(&mut replica).await.expect("offered");
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].device_id, gone.to_hex());
    assert!(drop_removed_trust(&mut replica, kept).await.is_err());
    let mut replica = reader.connect().await;
    drop_removed_trust(&mut replica, gone).await.expect("dropped");
    let trusted = store::list_trusted_devices(&reader.store, REPOSITORY).expect("trusted");
    assert_eq!(trusted, [kept.to_hex()]);
}

#[tokio::test]
async fn a_change_to_the_device_list_is_news_on_other_devices_only() {
    let team = Team::new();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let mut replica = owner.connect().await;
    let gone = Removal::Device(identity(REMOVED).device_id());
    remove(&mut replica, &mut account, &mut log, gone).await.expect("removed");
    reader.pull().await;

    let own = notices(&mut owner.connect().await).await.expect("own notices");
    assert!(own.changes.is_empty());
    let other = notices(&mut reader.connect().await).await.expect("other notices");
    assert!(!other.changes.is_empty());
}

#[tokio::test]
async fn a_removed_device_adds_nothing_but_its_earlier_comments_remain() {
    let team = Team::new();
    let gone = identity(REMOVED).device_id();
    let (owner, reader) = (team.device(OWNER), team.device(READER));
    let removed = team.device(REMOVED);
    removed.write("early");
    removed.publish().await;
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let mut replica = owner.connect().await;
    remove(&mut replica, &mut account, &mut log, Removal::Device(gone)).await.expect("removed");
    let replica = TeamDocument::<Threads>::new(9).expect("replica");
    write_thread(&replica, "late");
    let late = replica.all_updates().expect("updates");
    let form = UpdateForm::Difference;
    let late = SpaceEntry::seal(&team.keys, &identity(REMOVED), &document('a'), form, &late);
    let late = team.log.add(&late.expect("late entry"));
    for device in [&owner, &reader] {
        device.pull().await;
        assert_eq!(
            device.state(late),
            Some(StoredSpaceEntryState::Rejected(SpaceRejection::UnknownAuthor))
        );
        assert_eq!(device.threads(), ["early"]);
    }
}

#[tokio::test]
async fn two_admins_that_change_the_list_at_once_keep_both_changes_and_a_removal_holds() {
    let mut team = Team::new();
    let code = |seed| DeviceCode::new(&identity(seed), "device").expect("device code");
    let (second, new) = (code(SECOND), code(NEW));
    let pasted_at = team.keys.head();
    team.change(&[SpaceChange::Admit { code: &second, seat: Seat::Owner, pasted_at }]);
    let gone = identity(REMOVED).device_id();
    let (owner, other) = (team.device(OWNER), team.device(SECOND));
    let mut other = other.connect().await;
    let again = code(REMOVED).encode().expect("code");
    let again = paste(&mut other, &again).await.expect("pasted");

    let pasted_at = team.keys.head();
    let rival = [SpaceChange::Admit { code: &new, seat: Seat::NewMember, pasted_at }];
    let rival = team.keys.propose(&identity(SECOND), &rival).expect("rival record");
    let race = team.log.clone();
    team.log.with(|relay| {
        relay.on_put = Some(Box::new(move || {
            race.add(&rival);
        }));
    });
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let mut replica = owner.connect().await;
    remove(&mut replica, &mut account, &mut log, Removal::Device(gone)).await.expect("removed");

    let refused = admit(&mut other, &mut account, &mut log, &again, Seat::NewMember).await;
    assert!(matches!(
        refused.map(|_| ()),
        Err(Error::RelaySpace { reason: RelaySpaceError::AdmissionSpent })
    ));
    let listed = listed(&team.log);
    let lists = |seed| listed.contains(&(identity(seed).device_id().to_hex(), SpaceRole::Writer));
    assert_eq!([READER, NEW, REMOVED].map(lists), [true, true, false]);
}

struct Linked {
    root: tempfile::TempDir,
    remote: git2::Repository,
    local: git2::Repository,
    path: PathBuf,
    scope: Arc<RepositoryScope>,
    store: Arc<SqlStore>,
    log: MemoryLog,
    replica: SpaceReplica,
    documents: usize,
}

impl Linked {
    async fn new() -> Self {
        let root = tempfile::tempdir().expect("directory");
        let remote = git2::Repository::init_bare(root.path().join("remote.git")).expect("remote");
        commit_blobs(&remote, Some("refs/heads/main"), None, &[("src.txt", "one\n")], "fixture");
        remote.set_head("refs/heads/main").expect("head");
        let path = root.path().join("local");
        let url = remote.path().to_str().expect("path");
        let local = git2::Repository::clone(url, &path).expect("clone");
        let path = path.canonicalize().expect("canonical");
        let scope = Arc::new(RepositoryScope::default());
        let granted = repository_identity_from_directory(&path).expect("identity");
        scope.grant_repository_identity(granted, &path, GrantSource::UserDialog).expect("grant");
        let admission = Arc::new(scope.admit(&path).expect("admission"));
        let store = store::open_app_sql_store(&root.path().join(DATA)).expect("store");
        let store = Arc::new(store);
        let review = BranchReview::open(Arc::clone(&store), memory_vault(), &admission, "main");
        let review = review.expect("review");
        review.open_thread("src.txt", 1, "note").await.expect("thread");
        let mut log = MemoryLog::default();
        let mut account = Account::new(&log);
        let owner = Arc::new(identity(OWNER));
        let replica = create(Arc::clone(&store), owner, "owner", &mut account, &mut log);
        let replica = replica.await.expect("space");
        let linked =
            link(&store, path.to_str().expect("path"), space(), false, None).expect("link");
        assert!(linked.linked);
        let documents = linked.documents;
        Self { root, remote, local, path, scope, store, log, replica, documents }
    }

    fn document(&self) -> String {
        let commit = self.local.refname_to_id("refs/heads/main").expect("commit").to_string();
        let document = DocumentIdentity::new(&commit, TeamDocumentKind::Threads, "main");
        document.expect("document").name()
    }

    fn gate(&self) -> Arc<LeaseMutationAdmission> {
        let leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).expect("leases"));
        Arc::new(LeaseMutationAdmission::new(Arc::clone(&self.scope), leases))
    }

    async fn sync(&self) -> Result<()> {
        let request = TeamDocumentSyncRequest {
            remote_name: "origin".to_owned(),
            document: self.document(),
            take_ownership: false,
        };
        let request = TransportRequest {
            path: self.path.clone(),
            operation: TransportOperation::TeamDocumentSync { request },
            job: None,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: self.root.path().join(DATA),
        };
        execute_guarded_transport(
            Arc::clone(&self.scope),
            &GitScheduler::new(Default::default()).expect("scheduler"),
            Arc::new(NoCredentials),
            memory_vault(),
            self.gate(),
            request,
        )
        .await
        .map(|_| ())
    }

    fn assert_not_in_git(&self) {
        for repository in [&self.local, &self.remote] {
            assert_eq!(repository.references_glob(TEAM_REFS).expect("refs").count(), 0);
        }
    }
}

#[tokio::test]
async fn a_linked_repository_shares_its_existing_review_with_the_space_and_not_with_git() {
    let mut linked = Linked::new().await;
    assert_eq!(linked.documents, 1);
    let published = publish(&mut linked.replica, &mut linked.log).await.expect("publish");
    assert_eq!(published.published, 1);
    let refused = linked.sync().await;
    assert!(matches!(refused, Err(Error::RelaySpace { reason: RelaySpaceError::LinkedToSpace })));
    linked.assert_not_in_git();
}

#[tokio::test]
async fn a_peer_gets_a_linked_document_and_git_does_not() {
    let linked = Linked::new().await;
    let admission = Arc::new(linked.scope.admit(&linked.path).expect("admission"));
    let requester = identity(READER).device_id();
    let repository = trust_scope(&linked.store, admission.common()).expect("trust scope");
    store::trust_device(&linked.store, &repository, &requester.to_hex()).expect("trusted");
    let vault = memory_vault();
    vault.write(&[OWNER; 32]).expect("seed");
    let key = DeviceKey::load_existing(vault.as_ref()).expect("vault").expect("key");
    let replica = TeamDocumentReplica {
        scope: Arc::clone(&linked.scope),
        admission,
        scheduler: GitScheduler::new(Default::default()).expect("scheduler"),
        gate: linked.gate(),
        data_dir: linked.root.path().join(DATA),
        key: Arc::new(key),
        take_ownership: false,
    };
    let converged = replica.converge(linked.document(), requester, None).await.expect("converged");
    assert!(!converged.snapshot.is_empty());
    linked.assert_not_in_git();
}

#[tokio::test]
async fn linking_does_not_ask_about_a_checkout_whose_folder_is_gone() {
    let linked = Linked::new().await;
    let gone = linked.root.path().join("removed-worktree");
    let gone = gone.to_str().expect("path");
    store::record_authorized_repository(&linked.store, DurableGrantee::Gui, "removed", gone)
        .expect("grant");
    let path = linked.path.to_str().expect("path");
    let outcome = link(&linked.store, path, space(), false, None).expect("link");
    assert_eq!((outcome.linked, outcome.unknown_root), (true, Vec::new()));
}

#[tokio::test]
async fn a_repository_moves_to_another_space_only_after_unlinking_and_naming_the_earlier_one() {
    let linked = Linked::new().await;
    let other = SpaceId::from_bytes([8; 16]);
    let (keys, _) = SpaceKeys::create(other, &identity(OWNER), "owner").expect("space");
    let head = *keys.head().as_bytes();
    let role = SpaceRole::Admin;
    let stored = StoredSpace {
        genesis: head,
        head,
        seen: head,
        role,
        admin_work: None,
        unanswered_cuts: Vec::new(),
    };
    store::adopt_space(&linked.store, other.as_bytes(), &stored, &[]).expect("stored");
    let path = linked.path.to_str().expect("path");
    let relink = |moves_from| link(&linked.store, path, other, true, moves_from);
    let assert_refused = |moves_from| {
        assert!(matches!(
            relink(moves_from),
            Err(Error::RelaySpace { reason: RelaySpaceError::LinkedElsewhere { space: SPACE } })
        ));
        assert!(
            store::list_space_documents(&linked.store, other.as_bytes()).expect("list").is_empty()
        );
    };
    assert_refused(None);
    assert_refused(Some(space()));
    let repository = trust_scope_at(&linked.store, path).expect("trust scope");
    assert!(store::unlink_space_repository(&linked.store, &repository).expect("unlinked"));
    assert_refused(None);
    assert!(relink(Some(space())).expect("moved").linked);
}

#[tokio::test]
async fn a_repository_cloned_onto_a_reused_directory_number_inherits_no_team_trust() {
    let linked = Linked::new().await;
    let store = &linked.store;
    let id_file = linked.local.commondir().join(REPOSITORY_ID_FILE);
    let device = identity(READER).device_id().to_hex();
    let recognised = || trust_scope(store, linked.local.commondir()).expect("trust scope");
    let trusted = |repository: &str| {
        store::list_trusted_devices(store, repository).expect("trusted").contains(&device)
    };
    let trusted_anywhere =
        || store::list_all_trusted_devices(store).expect("devices").contains(&device);
    let repository = recognised();
    store::trust_device(store, &repository, &device).expect("trusted");
    let id = std::fs::read(&id_file).expect("repository id");
    assert_eq!(recognised(), repository);
    assert_eq!(std::fs::read(&id_file).expect("repository id"), id);
    assert!(trusted(&repository));
    assert!(store::get_space_link(store, &repository).expect("link").is_some());

    std::fs::remove_file(&id_file).expect("the deleted repository took its id with it");
    assert_eq!(recognised(), repository);
    assert_ne!(std::fs::read(&id_file).expect("new repository id"), id);
    assert!(!trusted(&repository));
    assert!(store::list_space_links(store).expect("links").is_empty());
    assert!(trusted_anywhere(), "the documents of the deleted repository still need the device");
    assert!(store::untrust_device(store, &repository, &device).expect("untrusted"));
    assert!(!trusted_anywhere());

    store::trust_device(store, &repository, &device).expect("trusted again");
    std::fs::remove_file(&id_file).expect("a third repository");
    assert_eq!(recognised(), repository);
    assert!(!trusted_anywhere());
}

#[tokio::test]
async fn a_removal_is_recorded_while_the_device_keeps_adding_entries() {
    let team = Team::new();
    let owner = team.device(OWNER);
    team.log.add(b"noise");
    let before = team.log.hashes().len();
    team.log.with(|relay| {
        relay.flood = 200;
        relay.answers_left = Some(0);
    });
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let removal = Removal::Device(identity(REMOVED).device_id());
    let outcome = remove(&mut owner.connect().await, &mut account, &mut log, removal).await;
    assert!(outcome.expect("removed").access_pending.is_some());
    let record = team.log.with(|relay| {
        let added = relay.entries[before..].iter();
        added.map(|(_, hash)| relay.blobs[hash].len()).position(|size| size > size_of::<u64>())
    });
    assert_eq!(record, Some(1));
}

#[tokio::test]
async fn a_join_reads_a_record_that_was_added_many_times_once() {
    let team = Team::new();
    team.log.with(|relay| {
        let (last, name) = relay.entries[1];
        relay.entries.extend((last + 1..last + 21).map(|seq| (seq, name)));
    });
    let code = AdmissionCode::new(ORIGIN, space(), team.keys.head(), None).expect("code");
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let reader = Arc::new(identity(READER));
    let offer = join(&reader, &mut account, &mut log, &code).await.expect("offer");
    assert_eq!(team.log.with(|relay| relay.reads), 2);
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    confirm(Arc::clone(&store), reader, offer).await.expect("joined");
    assert_eq!(store::list_space_entries(&store, &SPACE).expect("entries").len(), 2);
}

#[tokio::test]
async fn a_new_device_joins_by_code_and_a_recovery_code_brings_the_space_back() {
    let directories = [(); 3].map(|()| tempfile::tempdir().expect("directory"));
    let stores = directories
        .each_ref()
        .map(|path| Arc::new(store::open_app_sql_store(path.path()).expect("store")));
    let [first, joined, recovered] = stores;
    let mut log = MemoryLog::default();
    let mut account = Account::new(&log);
    let owner = Arc::new(identity(OWNER));
    let mut replica = create(first, owner, "owner", &mut account, &mut log).await.expect("space");
    let recovery = recovery_key(&mut replica).await.expect("recovery key");
    set_recovery(&mut replica, &mut account, &mut log, Some(&recovery)).await.expect("recovery");
    let code = DeviceCode::new(&identity(NEW), "new").expect("code").encode().expect("text");
    let pasted = paste(&mut replica, &code).await.expect("pasted");
    let code = admit(&mut replica, &mut account, &mut log, &pasted, Seat::NewMember).await;
    let new = Arc::new(identity(NEW));
    let offer = join(&new, &mut account, &mut log, &code.expect("admitted")).await.expect("offer");
    assert_eq!(offer.signer(), identity(OWNER).device_id());
    assert!(store::list_spaces(&joined).expect("spaces").is_empty());
    let mut replica = confirm(joined, new, offer).await.expect("joined");
    pull(&mut replica, &mut log).await.expect("pull");

    let code = recovery.to_code();
    let recovery = RecoveryKey::from_code(&code).expect("code");
    let offer = unlock(&recovery, &mut log, space()).await.expect("unlocked");
    let device = Arc::new(identity(SECOND));
    let replaced = recover(recovered, &recovery, device, "again", offer, &mut account, &mut log);
    let replaced = replaced.await.expect("recovered");
    replaced.replace_code(&mut account, &mut log).await.expect("replaced");
    let device = identity(SECOND).device_id().to_hex();
    assert!(listed(&log).contains(&(device, SpaceRole::Admin)));
    assert!(matches!(
        unlock(&recovery, &mut log, space()).await.map(|_| ()),
        Err(Error::RelaySpace { reason: RelaySpaceError::NotAdmitted })
    ));
}

#[tokio::test]
async fn a_second_device_is_removed_while_the_first_cut_has_no_answer() {
    let team = Team::new();
    let owner = team.device(OWNER);
    let [first, second] = [REMOVED, READER].map(|seed| identity(seed).device_id());
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    account.silent = vec![AccessCut::Device(first)];
    let mut replica = owner.connect().await;
    for device in [first, second] {
        let outcome = remove(&mut replica, &mut account, &mut log, Removal::Device(device)).await;
        assert!(outcome.expect("removed").access_pending.is_some());
    }
    assert_eq!(listed(&team.log).len(), 1);
    account.silent.clear();
    account.cuts.lock().expect("cuts").clear();
    for left in [1, 0] {
        let outcome = resume(&mut replica, &mut account, &mut log).await.expect("resumed");
        assert!(outcome.access_pending.is_none());
        let cuts = std::mem::take(&mut *account.cuts.lock().expect("cuts"));
        assert_eq!(cuts.len(), left);
        assert!(cuts.iter().all(|(access, _)| *access == AccessCut::Device(first)));
    }
}

#[tokio::test]
async fn the_oldest_cut_without_an_answer_is_dropped_and_reported_when_the_list_is_full() {
    let team = Team::new();
    let owner = team.device(OWNER);
    let gone = identity(REMOVED).device_id();
    let earlier: Vec<[u8; 32]> =
        (0..=u8::MAX).map(|byte| [byte; 32]).take(store::MAX_UNANSWERED_CUTS).collect();
    store::update_space(&owner.store, &SPACE, |space| {
        space.unanswered_cuts =
            earlier.iter().copied().map(StoredSpaceChange::RemoveDevice).collect();
    })
    .expect("cuts");
    let mut log = team.log.clone();
    let mut account = Account::new(&team.log);
    let cut = |device: &[u8; 32]| AccessCut::Device(DeviceId::from_bytes(*device));
    account.silent = earlier.iter().map(cut).chain([AccessCut::Device(gone)]).collect();
    let mut replica = owner.connect().await;
    let outcome = remove(&mut replica, &mut account, &mut log, Removal::Device(gone)).await;
    assert_eq!(outcome.expect("removed").dropped_cuts, [cut(&earlier[0])]);
    let kept = store::get_space(&owner.store, &SPACE).expect("get").expect("stored").space;
    assert_eq!(
        kept.unanswered_cuts.last(),
        Some(&StoredSpaceChange::RemoveDevice(*gone.as_bytes()))
    );
}

#[tokio::test]
async fn a_recovery_code_does_not_follow_an_admin_removed_before_it_was_made() {
    let mut team = Team::new();
    let second = DeviceCode::new(&identity(SECOND), "device").expect("device code");
    let pasted_at = team.keys.head();
    team.change(&[SpaceChange::Admit { code: &second, seat: Seat::Owner, pasted_at }]);
    let held = blobs(&team.log);
    let held = held.iter().map(Vec::as_slice);
    let earlier = team.keys.head();
    let rogue = SpaceKeys::pinned(space(), earlier, &identity(SECOND), held).expect("earlier");
    team.change(&[SpaceChange::RemoveDevice(identity(SECOND).device_id())]);
    let recovery = RecoveryKey::generate(team.keys.head()).expect("recovery key");
    let device = SpaceIdentity::of_recovery(&recovery).expect("identity");
    let code = DeviceCode::new(&device, "recovery").expect("recovery code");
    team.change(&[SpaceChange::Recovery(Some((&code, team.keys.head())))]);
    let branch = [SpaceChange::Recovery(Some((&code, earlier)))];
    let branch = rogue.propose(&identity(SECOND), &branch).expect("branch");
    team.log.add(&branch);
    let mut order = team.log.hashes();
    order.rotate_right(1);
    team.log.arrange(&order);
    let offer = unlock(&recovery, &mut team.log.clone(), space()).await.expect("unlocked");
    assert_eq!(offer.signer(), identity(OWNER).device_id());
}
