use std::path::Path;
use std::sync::{Arc, Mutex};

use agents::{LeaseService, SystemLeaseClock};
use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use git_fixtures::commit_blobs;
use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::{QuotaClaim, SpaceRole};
use store::{SpaceRejection, StoredSpaceEntryState};
use team_docs::{
    DeviceCode, DocumentIdentity, RecoveryKey, Seat, SpaceChange, SpaceEntry, SpaceId,
    SpaceIdentity, TeamDocument, TeamDocumentKind, Threads, UpdateForm, Zeroizing,
};
use workspace_runtime::branch_review::BranchReview;
use workspace_runtime::gitvane_account::RelayFuture;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::space_admin::{
    AccessCut, Removal, SpaceAccount, admit, confirm, create, join, paste, recover, remove, resume,
    set_recovery, unlock,
};
use workspace_runtime::space_link::link;
use workspace_runtime::space_sync::{publish, pull};
use workspace_runtime::team_document_sync::TeamDocumentSyncRequest;
use workspace_runtime::transport::{
    TransportOperation, TransportRequest, execute_guarded_transport,
};

use crate::memory_key_vault::memory_vault;
use crate::space_sync::{
    MemoryLog, OWNER, READER, REMOVED, REPOSITORY, SPACE, Team, document, identity, space,
    write_thread,
};

const ORIGIN: &str = "https://relay.example";
const INVITE: &str = "invite";
const SECOND: u8 = 4;
const NEW: u8 = 5;
const TEAM_REFS: &str = "refs/gitvane/team/*";

#[derive(Clone)]
struct Account {
    log: MemoryLog,
    cuts: Arc<Mutex<Vec<(AccessCut, usize)>>>,
}

impl Account {
    fn new(log: &MemoryLog) -> Self {
        Self { log: log.clone(), cuts: Arc::default() }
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

    fn cut_access<'a>(&'a mut self, _: SpaceId, cut: &'a AccessCut) -> RelayFuture<'a, ()> {
        let answer = self.log.answer(|relay| {
            let entries = relay.entries.len();
            self.cuts.lock().expect("cuts").push((cut.clone(), entries));
            Ok(())
        });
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

async fn listed(log: &MemoryLog) -> Vec<(String, SpaceRole)> {
    let offer = unlock(&identity(OWNER), &mut log.clone(), space()).await.expect("space");
    let devices = offer.status().devices;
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
        Ok(outcome) => assert_eq!(outcome.access_refused.is_some(), stopped),
        Err(_) => {
            resume(&mut owner.connect().await, &mut account, &mut log).await.expect("resumed");
        }
    }
    if let Some((_, entries)) = account.cuts.lock().expect("cuts").first() {
        assert_eq!(*entries, before);
    }
    assert_eq!(team.log.hashes().len(), before + 2);
    assert_eq!(team.log.with(|relay| relay.claims.clone()), [QuotaClaim::OwnerReserve; 2]);
    assert!(listed(&team.log).await.iter().all(|(device, _)| *device != gone.to_hex()));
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
    let listed = listed(&team.log).await;
    let lists = |seed| listed.contains(&(identity(seed).device_id().to_hex(), SpaceRole::Writer));
    assert_eq!([READER, NEW, REMOVED].map(lists), [true, true, false]);
}

#[tokio::test]
async fn a_linked_repository_shares_its_existing_review_with_the_space_and_not_with_git() {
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
    let data = root.path().join("data");
    let store = Arc::new(store::open_app_sql_store(&data).expect("store"));
    let review = BranchReview::open(Arc::clone(&store), memory_vault(), &admission, "main");
    let review = review.expect("review");
    review.open_thread("src.txt", 1, "note").await.expect("thread");

    let mut log = MemoryLog::default();
    let mut account = Account::new(&log);
    let owner = Arc::new(identity(OWNER));
    let mut replica =
        create(Arc::clone(&store), owner, "owner", &mut account, &mut log).await.expect("space");
    let linked = link(&store, path.to_str().expect("path"), space(), false).expect("link");
    assert!(linked.linked);
    assert_eq!(linked.documents, 1);
    assert_eq!(publish(&mut replica, &mut log).await.expect("publish").published, 1);

    let commit = local.refname_to_id("refs/heads/main").expect("commit").to_string();
    let document = DocumentIdentity::new(&commit, TeamDocumentKind::Threads, "main");
    let refused = sync(&scope, &path, &data, document.expect("document").name()).await;
    assert!(matches!(refused, Err(Error::RelaySpace { reason: RelaySpaceError::LinkedToSpace })));
    for repository in [&local, &remote] {
        assert_eq!(repository.references_glob(TEAM_REFS).expect("refs").count(), 0);
    }
}

async fn sync(scope: &Arc<RepositoryScope>, path: &Path, data: &Path, name: String) -> Result<()> {
    let leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).expect("leases"));
    let request = TeamDocumentSyncRequest {
        remote_name: "origin".to_owned(),
        document: name,
        take_ownership: false,
    };
    let request = TransportRequest {
        path: path.to_path_buf(),
        operation: TransportOperation::TeamDocumentSync { request },
        job: None,
        environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
        data_dir: data.to_path_buf(),
    };
    execute_guarded_transport(
        Arc::clone(scope),
        &GitScheduler::new(Default::default()).expect("scheduler"),
        Arc::new(NoCredentials),
        memory_vault(),
        Arc::new(LeaseMutationAdmission::new(Arc::clone(scope), leases)),
        request,
    )
    .await
    .map(|_| ())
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
    let recovery = RecoveryKey::generate().expect("recovery key");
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

    let recovery = Arc::new(SpaceIdentity::of_recovery(&recovery).expect("identity"));
    let offer = unlock(&recovery, &mut log, space()).await.expect("unlocked");
    let device = Arc::new(identity(SECOND));
    recover(recovered, recovery, device, "again", offer, &mut account, &mut log)
        .await
        .expect("recovered");
    let device = identity(SECOND).device_id().to_hex();
    assert!(listed(&log).await.contains(&(device, SpaceRole::Admin)));
}
