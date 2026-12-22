#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::cell::RefCell;
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use agents::{LeaseService, SystemLeaseClock};
use git_engine::{publish_team_document, read_team_document_updates};
use gitvane_core::team_document_endpoint::{PeerDocumentReplica, choose_team_relay};
use providers::team_document_iroh::{Converged, TeamDocumentEndpoint};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::multiplan::MultiplanSize;
use shared_types::pull_request_snapshot::{
    PullRequestSnapshotKey, PullRequestSnapshotManifest, SnapshotResource, SnapshotResourceState,
};
use shared_types::{PresenceSettings, TeamRelay};
use store::{
    CredentialReference, DocumentHolding, ForeignOwner, LocalDirectoryPath, ProviderAccountRecord,
    ProviderHost, ProviderRepositoryRecord, RecordId, RepositoryRecord, StoredDeployment,
    StoredProviderKind,
};
use team_docs::{
    DeviceId, DeviceKey, KeyVault, MAX_PROVIDER_THREAD_BYTES, MultiplanDocument, ProgrammeGroup,
    ProgrammeOutline, ProgrammePlan, ProgrammeStatement, SignedUpdate, ThreadComment,
    ThreadDocument, ThreadRecord,
};
use workspace_runtime::branch_review::BranchReview;
use workspace_runtime::jobs::{GitScheduler, SchedulerLimits};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::presence::PresenceHost;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::team_document_sync::document_repository;
use workspace_runtime::team_identity::{
    create_graph_document, list_changes, rebind_documents, rebind_plan,
};

const DOCUMENT: &str = "multiplan-replica-e2e";
const THREAD_DOCUMENT: &str = "pr-threads-replica-e2e";
const GRAPH_DOCUMENT: &str = "graph-replica-e2e";
const SERVER_PLAN: &str = "server-plan";
const CLIENT_PLAN: &str = "client-plan";
const SERVER_TITLE: &str = "Server rollout";
const CLIENT_TITLE: &str = "Client rollout";
const SERVER_SEED_PEER: u64 = 1001;
const CLIENT_SEED_PEER: u64 = 1002;
const MERGE_PEER: u64 = 1003;
const LEASE_CAPACITY: usize = 2;

#[derive(Default)]
struct MemoryVault(RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

struct Side {
    _root: tempfile::TempDir,
    repository: String,
    replica: Arc<PeerDocumentReplica>,
}

fn trust_for(data_dir: &Path, repository: &Path, devices: &[&DeviceId]) -> String {
    let store = store::open_peer_sql_store(data_dir).unwrap();
    let common = git2::Repository::open(repository).unwrap().path().to_path_buf();
    let scope = repository_identity_from_directory(&common).unwrap().as_str().to_owned();
    for device in devices {
        store::trust_device(&store, &scope, &device.to_hex()).unwrap();
    }
    scope
}

fn open_replica(
    data_dir: PathBuf,
    repository: &Path,
    vault: &MemoryVault,
) -> Arc<PeerDocumentReplica> {
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(repository).unwrap();
    scope.grant_repository_identity(identity, repository, GrantSource::UserDialog).unwrap();
    let admission = Arc::new(scope.admit(repository).unwrap());
    let leases = Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    Arc::new(PeerDocumentReplica(
        workspace_runtime::team_document_sync::PeerDocumentReplica::open(
            scope, admission, scheduler, gate, data_dir, vault,
        )
        .unwrap(),
    ))
}

fn statement(plan: &str, title: &str) -> ProgrammeStatement {
    ProgrammeStatement {
        outline: ProgrammeOutline { title: title.to_owned(), goal: None },
        groups: vec![ProgrammeGroup { id: "g".to_owned(), label: "Group".to_owned(), order: 0 }],
        plans: vec![ProgrammePlan {
            id: plan.to_owned(),
            key: plan.to_owned(),
            title: title.to_owned(),
            repository: "acme/app".to_owned(),
            group: "g".to_owned(),
            steps: Vec::new(),
            size: MultiplanSize::S,
            estimated_minutes: None,
            url: None,
        }],
        dependencies: Vec::new(),
        facts: Vec::new(),
    }
}

fn side(vault: &MemoryVault, other: &DeviceId, seed_peer: u64, plan: &str, title: &str) -> Side {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let repository_text = repository.to_str().unwrap().to_owned();
    let seed = MultiplanDocument::named(DOCUMENT, seed_peer).unwrap();
    let key = DeviceKey::load_or_create_marked(vault).unwrap().0;
    seed.state(&key, Some(&statement(plan, title))).unwrap();
    publish_team_document(
        &repository_text,
        DOCUMENT,
        &format!("{seed_peer:016x}"),
        &SignedUpdate::seal(&key, DOCUMENT, &seed.snapshot().unwrap()).unwrap(),
    )
    .unwrap();
    let data_dir = root.path().join("data");
    let own = key.device_id();
    trust_for(&data_dir, &repository, &[&own, other]);
    let replica = open_replica(data_dir, &repository, vault);
    Side { _root: root, repository: repository_text, replica }
}

fn merged_titles(repository: &str, trusted: &HashSet<DeviceId>) -> Vec<Option<String>> {
    let members = trusted.iter().map(DeviceId::to_hex).collect();
    let merged = MultiplanDocument::named(DOCUMENT, MERGE_PEER).unwrap();
    for update in read_team_document_updates(repository, DOCUMENT).unwrap().updates {
        let opened = SignedUpdate::open(&update.bytes, DOCUMENT, repository, trusted).unwrap();
        merged.merge(opened.payload()).unwrap();
    }
    let programme = merged.programme(&members).unwrap().unwrap();
    let title = |plan: &str| {
        let held = programme.plans.iter().find(|held| held.plan.id == plan);
        held.map(|held| held.plan.title.clone())
    };
    vec![title(SERVER_PLAN), title(CLIENT_PLAN)]
}

#[tokio::test]
async fn peer_document_replicas_converge_over_iroh_through_stored_routes() {
    let server_vault = MemoryVault::default();
    let client_vault = MemoryVault::default();
    let server_device = DeviceKey::load_or_create_marked(&server_vault).unwrap().0.device_id();
    let client_device = DeviceKey::load_or_create_marked(&client_vault).unwrap().0.device_id();
    let server = side(&server_vault, &client_device, SERVER_SEED_PEER, SERVER_PLAN, SERVER_TITLE);
    let client = side(&client_vault, &server_device, CLIENT_SEED_PEER, CLIENT_PLAN, CLIENT_TITLE);
    assert_eq!(server.replica.0.key().device_id(), server_device);
    assert_eq!(client.replica.0.key().device_id(), client_device);

    let trusted = Arc::clone(&server.replica);
    let presence = Arc::new(PresenceHost::new(server_device, move || trusted.0.trusted_devices()));
    let endpoint =
        Arc::new(TeamDocumentEndpoint::bind(server.replica.0.key(), None).await.unwrap());
    let port = endpoint.bound_sockets().first().unwrap().port();
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let serving = tokio::spawn({
        let endpoint = Arc::clone(&endpoint);
        let replica = Arc::clone(&server.replica);
        async move { endpoint.serve(replica, presence).await }
    });

    server.replica.0.converge(DOCUMENT.to_owned(), server_device, None).await.unwrap();
    client.replica.0.remember_peer_address(&server_device, address).unwrap();
    let routes = client.replica.0.peer_routes().unwrap();
    assert_eq!(routes, vec![(server_device, vec![address])]);
    let dialer = TeamDocumentEndpoint::bind(client.replica.0.key(), None).await.unwrap();
    let outcomes = dialer.sync_peers(client.replica.as_ref(), DOCUMENT, &routes).await;

    serving.abort();
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].result.as_ref().unwrap().is_empty());
    let expected = vec![Some(SERVER_TITLE.to_owned()), Some(CLIENT_TITLE.to_owned())];
    let trusted = HashSet::from([server_device, client_device]);
    assert_eq!(merged_titles(&client.repository, &trusted), expected);
    assert_eq!(merged_titles(&server.repository, &trusted), expected);
}

#[tokio::test]
async fn a_device_trusted_for_one_repository_is_refused_the_documents_of_another() {
    let server_vault = MemoryVault::default();
    let client_vault = MemoryVault::default();
    let server_device = DeviceKey::load_or_create_marked(&server_vault).unwrap().0.device_id();
    let client_device = DeviceKey::load_or_create_marked(&client_vault).unwrap().0.device_id();
    let client = side(&client_vault, &server_device, CLIENT_SEED_PEER, CLIENT_PLAN, CLIENT_TITLE);

    let server_root = tempfile::tempdir().unwrap();
    let data_dir = server_root.path().join("data");
    let trusted_repository = server_root.path().join("trusted");
    let untrusted_repository = server_root.path().join("untrusted");
    git2::Repository::init(&trusted_repository).unwrap();
    git2::Repository::init(&untrusted_repository).unwrap();
    let trusted_scope =
        trust_for(&data_dir, &trusted_repository, &[&server_device, &client_device]);
    let untrusted_scope = trust_for(&data_dir, &untrusted_repository, &[&server_device]);
    let trusted_replica = open_replica(data_dir.clone(), &trusted_repository, &server_vault);
    let untrusted_replica = open_replica(data_dir, &untrusted_repository, &server_vault);

    let trusted_hex = trusted_replica.0.trusted_devices().unwrap();
    assert!(!trusted_hex.is_empty());
    assert_ne!(trusted_scope, untrusted_scope);
    assert!(trusted_hex.contains(&client_device.to_hex()));
    assert!(!untrusted_replica.0.trusted_devices().unwrap().contains(&client_device.to_hex()));

    let converged = untrusted_replica.0.converge(DOCUMENT.to_owned(), client_device, None).await;
    assert!(matches!(
        converged,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer })
    ));

    let outcomes = sync_against(&untrusted_replica, &client, server_device).await;
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].result.is_err());

    trusted_replica.0.converge(DOCUMENT.to_owned(), server_device, None).await.unwrap();
    let outcomes = sync_against(&trusted_replica, &client, server_device).await;
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].result.is_ok());
}

async fn sync_against(
    server: &Arc<PeerDocumentReplica>,
    client: &Side,
    server_device: DeviceId,
) -> Vec<providers::team_document_iroh::PeerSyncOutcome> {
    let trusted = Arc::clone(server);
    let presence = Arc::new(PresenceHost::new(server_device, move || trusted.0.trusted_devices()));
    let endpoint = Arc::new(TeamDocumentEndpoint::bind(server.0.key(), None).await.unwrap());
    let port = endpoint.bound_sockets().first().unwrap().port();
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let serving = tokio::spawn({
        let endpoint = Arc::clone(&endpoint);
        let replica = Arc::clone(server);
        async move { endpoint.serve(replica, presence).await }
    });
    let routes = vec![(server_device, vec![address])];
    let dialer = TeamDocumentEndpoint::bind(client.replica.0.key(), None).await.unwrap();
    let outcomes = dialer.sync_peers(client.replica.as_ref(), DOCUMENT, &routes).await;
    serving.abort();
    outcomes
}

fn over_cap_provider_threads() -> Vec<u8> {
    let record = ThreadRecord {
        origin: None,
        path: None,
        line: None,
        resolved: false,
        comments: vec![ThreadComment {
            external_id: None,
            author: "ann".to_owned(),
            body: "b".repeat(MAX_PROVIDER_THREAD_BYTES),
        }],
    };
    let document = loro::LoroDoc::new();
    document
        .get_map("provider_threads")
        .insert("github:t1", serde_json::to_string(&record).unwrap())
        .unwrap();
    document.commit();
    document.export(loro::ExportMode::snapshot()).unwrap()
}

#[tokio::test]
async fn own_peer_ref_signed_by_another_trusted_device_is_capped_and_skipped() {
    let own_vault = MemoryVault::default();
    let other_vault = MemoryVault::default();
    let own = DeviceKey::load_or_create_marked(&own_vault).unwrap().0;
    let other = DeviceKey::load_or_create_marked(&other_vault).unwrap().0;
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let repository_text = repository.to_str().unwrap();
    let data_dir = root.path().join("data");
    trust_for(&data_dir, &repository, &[&own.device_id(), &other.device_id()]);
    let replica = open_replica(data_dir, &repository, &own_vault);
    let converge = || replica.0.converge(THREAD_DOCUMENT.to_owned(), other.device_id(), None);
    converge().await.unwrap();
    let updates = read_team_document_updates(repository_text, THREAD_DOCUMENT).unwrap().updates;
    assert_eq!(updates.len(), 1);
    let publish = |key: &DeviceKey| {
        let payload = over_cap_provider_threads();
        let sealed = SignedUpdate::seal(key, THREAD_DOCUMENT, &payload).unwrap();
        publish_team_document(repository_text, THREAD_DOCUMENT, &updates[0].peer, &sealed).unwrap();
    };

    publish(&other);
    let skipped = converge().await.unwrap().skipped;
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].reason, TeamDocumentRejection::ThreadTooLarge);
    assert_eq!(skipped[0].peer.as_deref(), Some(updates[0].peer.as_str()));

    publish(&own);
    converge().await.unwrap();
}

const BRANCH: &str = "feature";
const PULL_REQUEST: u64 = 7;

fn commit_branch(path: &Path, message: &str) -> String {
    let repository = git2::Repository::open(path).unwrap();
    let time = git2::Time::new(0, 0);
    let author = git2::Signature::new("ann", "ann@example.com", &time).unwrap();
    let tree = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree).unwrap();
    let commit = repository.commit(None, &author, &author, message, &tree, &[]).unwrap();
    repository.branch(BRANCH, &repository.find_commit(commit).unwrap(), false).unwrap();
    commit.to_string()
}

fn scoped_name(prefix: &str, root: &str, scope: &str) -> String {
    let digest = Sha256::new().chain_update(root).chain_update([0]).chain_update(scope).finalize();
    let mut name = format!("{prefix}-{digest:x}");
    name.truncate(git_engine::MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH);
    name
}

async fn link_provider(data_dir: &Path, repository: &Path) -> String {
    let store = store::open_peer_sql_store(data_dir).unwrap();
    let common = repository.join(".git").canonicalize().unwrap();
    let account = ProviderAccountRecord {
        id: RecordId::generate().unwrap(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse("github.com").unwrap(),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "account-1".to_owned(),
        credential_reference: CredentialReference::parse("keychain:credential-1").unwrap(),
        login: None,
    };
    store.upsert_provider_account(account.clone()).await.unwrap();
    let provider = ProviderRepositoryRecord {
        id: RecordId::generate().unwrap(),
        provider_account_id: account.id,
        remote_repository_id: "remote-repo-1".to_owned(),
        display_name: "widgets".to_owned(),
        full_path: "owner/widgets".to_owned(),
    };
    store.seed_provider_repository(provider.clone()).await.unwrap();
    let local = RepositoryRecord {
        id: RecordId::generate().unwrap(),
        canonical_git_dir: LocalDirectoryPath::parse(common.to_str().unwrap()).unwrap(),
        display_name: "widgets".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.persist_repository_provider_link(local, provider.clone(), 1).await.unwrap();
    let resources = SnapshotResource::ALL.into_iter().map(SnapshotResourceState::pending).collect();
    store
        .cache_pull_request_snapshot(PullRequestSnapshotManifest {
            key: PullRequestSnapshotKey {
                provider_repository_id: provider.id.as_str().to_owned(),
                number: PULL_REQUEST,
            },
            provider_account_id: provider.provider_account_id.as_str().to_owned(),
            head_oid: "1".repeat(40),
            base_oid: None,
            pinned_at: 1,
            resources,
            pinned: true,
            opened_at: 1,
        })
        .await
        .unwrap();
    scoped_name("pr-threads", "https://github.com:443\0remote-repo-1", &PULL_REQUEST.to_string())
}

#[tokio::test]
async fn a_peer_of_one_repository_cannot_read_or_write_the_documents_of_another() {
    let server_vault = MemoryVault::default();
    let first_vault = MemoryVault::default();
    let second_vault = MemoryVault::default();
    let server = DeviceKey::load_or_create_marked(&server_vault).unwrap().0.device_id();
    let first_peer = DeviceKey::load_or_create_marked(&first_vault).unwrap().0;
    let second_peer = DeviceKey::load_or_create_marked(&second_vault).unwrap().0;
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("data");
    let first = root.path().join("first");
    let second = root.path().join("second");
    git2::Repository::init(&first).unwrap();
    git2::Repository::init(&second).unwrap();
    let first_root = commit_branch(&first, "first");
    let second_root = commit_branch(&second, "second");
    trust_for(&data_dir, &first, &[&server, &first_peer.device_id()]);
    trust_for(&data_dir, &second, &[&server, &second_peer.device_id()]);
    let first_replica = open_replica(data_dir.clone(), &first, &server_vault);
    let second_replica = open_replica(data_dir.clone(), &second, &server_vault);
    let first_branch = scoped_name("branch-review-threads", &first_root, BRANCH);
    let second_branch = scoped_name("branch-review-threads", &second_root, BRANCH);
    let linked_threads = link_provider(&data_dir, &second).await;
    let first_documents = ["multiplan-first-notes".to_owned(), first_branch];
    let second_documents = ["multiplan-second-notes".to_owned(), second_branch, linked_threads];
    let sealed = |peer: &DeviceKey, document: &str| {
        let empty = ThreadDocument::new(MERGE_PEER).unwrap().snapshot().unwrap();
        Some(SignedUpdate::seal(peer, document, &empty).unwrap())
    };
    let declined = |answer: Result<Converged>| {
        matches!(
            answer,
            Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch })
        )
    };
    for (replica, documents) in
        [(&first_replica, &first_documents[..]), (&second_replica, &second_documents[..2])]
    {
        assert!(!documents.is_empty());
        for document in documents {
            replica.0.converge(document.clone(), server, None).await.unwrap();
        }
    }

    let sides = [
        (&first_replica, &first_peer, &first_documents[..], &second_documents[..]),
        (&second_replica, &second_peer, &second_documents[..], &first_documents[..]),
    ];
    for (replica, peer, own, foreign) in sides {
        assert!(!own.is_empty() && !foreign.is_empty());
        for document in own {
            let remote = sealed(peer, document);
            replica.0.converge(document.clone(), peer.device_id(), remote).await.unwrap();
        }
        for document in foreign {
            let remote = sealed(peer, document);
            assert!(declined(replica.0.converge(document.clone(), peer.device_id(), remote).await));
        }
    }

    let unused = "multiplan-unused";
    let remote = sealed(&first_peer, unused);
    let answer = first_replica.0.converge(unused.to_owned(), first_peer.device_id(), remote).await;
    assert!(declined(answer));
    let store = store::open_peer_sql_store(&data_dir).unwrap();
    assert_eq!(store::team_document_repository(&store, unused).unwrap(), None);

    let moved = &second_documents[0];
    let owner = store::team_document_repository(&store, moved).unwrap();
    assert!(owner.is_some());
    let refused = first_replica.0.converge(moved.clone(), first_peer.device_id(), None).await;
    assert!(matches!(
        refused,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere })
    ));
    assert_eq!(store::team_document_repository(&store, moved).unwrap(), owner);

    let taking = Arc::into_inner(open_replica(data_dir, &first, &server_vault)).unwrap();
    let taking = taking.0.taking_ownership();
    taking.converge(moved.clone(), first_peer.device_id(), None).await.unwrap();
    assert_ne!(store::team_document_repository(&store, moved).unwrap(), owner);
}

#[derive(Default)]
struct SharedVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for SharedVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }
}

#[tokio::test]
async fn a_peer_of_one_fork_cannot_reach_the_branch_review_of_the_other() {
    let server_vault = MemoryVault::default();
    let peer_vault = MemoryVault::default();
    let server = DeviceKey::load_or_create_marked(&server_vault).unwrap().0.device_id();
    let peer = DeviceKey::load_or_create_marked(&peer_vault).unwrap().0;
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("data");
    let first = root.path().join("first");
    let second = root.path().join("second");
    git2::Repository::init(&first).unwrap();
    git2::Repository::init(&second).unwrap();
    let shared_root = commit_branch(&first, "fork");
    assert_eq!(commit_branch(&second, "fork"), shared_root);
    trust_for(&data_dir, &first, &[&server, &peer.device_id()]);
    let replica = open_replica(data_dir.clone(), &first, &server_vault);
    let document = scoped_name("branch-review-threads", &shared_root, BRANCH);
    replica.0.converge(document.clone(), server, None).await.unwrap();

    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&second).unwrap();
    scope.grant_repository_identity(identity, &second, GrantSource::UserDialog).unwrap();
    let admission = Arc::new(scope.admit(&second).unwrap());
    let store = Arc::new(store::open_peer_sql_store(&data_dir).unwrap());
    let vault = Arc::new(SharedVault::default());
    let review = BranchReview::open(Arc::clone(&store), vault, &admission, BRANCH).unwrap();
    review.open_thread("src/lib.rs", 1, "private").await.unwrap();

    let reviewed = store::list_team_changes(&store, &document).unwrap();
    assert!(!reviewed.is_empty());
    let empty = ThreadDocument::new(MERGE_PEER).unwrap().snapshot().unwrap();
    let remote = Some(SignedUpdate::seal(&peer, &document, &empty).unwrap());
    let answer = replica.0.converge(document.clone(), peer.device_id(), remote).await;
    assert!(matches!(
        answer,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch })
    ));
    assert_eq!(store::list_team_changes(&store, &document).unwrap(), reviewed);
    let local = replica.0.converge(document, server, None).await;
    assert!(matches!(
        local,
        Err(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere })
    ));
}

#[test]
fn a_programme_document_syncs_only_from_the_repository_that_holds_it() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let data_dir = base.join("data");
    let scope = RepositoryScope::default();
    let [holder, requested] = ["holder", "requested"].map(|name| {
        let path = base.join(name);
        git2::Repository::init(&path).unwrap();
        let identity = repository_identity_from_directory(&path).unwrap();
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
        path
    });
    let owner = trust_for(&data_dir, &holder, &[]);
    let store = store::open_peer_sql_store(&data_dir).unwrap();
    let resolve = || document_repository(&store, &scope, DOCUMENT, requested.clone());

    assert_eq!(resolve().unwrap(), requested);
    assert!(store::claim_team_document(&store, DOCUMENT, &owner, ForeignOwner::Keep).unwrap());
    assert_eq!(resolve().unwrap(), holder);
    scope
        .remove_repository_grant(repository_identity_from_directory(&holder).unwrap().as_str())
        .unwrap();
    assert!(matches!(
        resolve(),
        Err(Error::TeamDocumentRef { reason: TeamDocumentRejection::OwnedElsewhere, .. })
    ));
    assert_eq!(store::team_document_repository(&store, DOCUMENT).unwrap(), Some(owner));
}

#[test]
fn documents_leave_a_repository_only_after_the_user_was_told_which_checkouts_are_unreachable() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let store = store::open_peer_sql_store(&base.join("data")).unwrap();
    let vault = MemoryVault::default();
    let scope = RepositoryScope::default();
    let [first, second] = ["first", "second"].map(|name| {
        let path = base.join(name);
        git2::Repository::init(&path).unwrap();
        let identity = repository_identity_from_directory(&path).unwrap();
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
        (scope.admit(&path).unwrap(), path)
    });
    create_graph_document(&store, &vault, &first.0, GRAPH_DOCUMENT).unwrap();
    let holder = store::team_document_repository(&store, GRAPH_DOCUMENT).unwrap();

    let ungranted = rebind_plan(&store, &second.0, GRAPH_DOCUMENT).unwrap().unwrap();
    assert!(ungranted.unreachable.is_empty());
    assert_eq!((ungranted.documents, ungranted.trusted_devices), (1, 1));
    assert_eq!(store::team_document_repository(&store, GRAPH_DOCUMENT).unwrap(), holder);

    let path = first.1.to_str().unwrap();
    let identity = repository_identity_from_directory(&first.1).unwrap();
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Cli,
        identity.as_str(),
        path,
    )
    .unwrap();
    for refused in [
        rebind_plan(&store, &second.0, GRAPH_DOCUMENT).err(),
        rebind_documents(&store, &second.0, &ungranted).err(),
    ] {
        assert!(matches!(
            refused,
            Some(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere })
        ));
    }

    std::fs::remove_dir_all(&first.1).unwrap();
    let plan = rebind_plan(&store, &second.0, GRAPH_DOCUMENT).unwrap().unwrap();
    assert_eq!(plan.unreachable, [path]);
    let rebound = rebind_documents(&store, &second.0, &plan).unwrap();

    assert_eq!(rebound.documents, [GRAPH_DOCUMENT]);
    assert!(rebound.contested.is_empty());
    assert!(rebind_plan(&store, &second.0, GRAPH_DOCUMENT).unwrap().is_none());
    assert_eq!(list_changes(&store, GRAPH_DOCUMENT).unwrap().len(), 1);
}

struct StoredReview {
    _root: tempfile::TempDir,
    data_dir: PathBuf,
    repository: PathBuf,
    vault: MemoryVault,
    device: DeviceId,
    scope: String,
    document: String,
}

fn unowned_stored_review() -> StoredReview {
    let vault = MemoryVault::default();
    let device = DeviceKey::load_or_create_marked(&vault).unwrap().0.device_id();
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("data");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let scope = trust_for(&data_dir, &repository, &[&device]);
    let document = scoped_name("branch-review-threads", "root", BRANCH);
    let store = store::open_peer_sql_store(&data_dir).unwrap();
    store::merge_team_snapshot(&store, &document, |_| {
        ThreadDocument::new(MERGE_PEER).unwrap().snapshot()
    })
    .unwrap();
    StoredReview { _root: root, data_dir, repository, vault, device, scope, document }
}

fn refused_as_owned_elsewhere(answer: Result<Converged>) -> bool {
    matches!(answer, Err(Error::TeamDocument { reason: TeamDocumentRejection::OwnedElsewhere }))
}

#[tokio::test]
async fn taking_over_a_contested_document_clears_the_mark_and_syncs_again() {
    let review = unowned_stored_review();
    let store = store::open_peer_sql_store(&review.data_dir).unwrap();
    let held =
        store::claim_team_document(&store, &review.document, &review.scope, ForeignOwner::Contest)
            .unwrap();
    assert!(!held);
    let replica = open_replica(review.data_dir.clone(), &review.repository, &review.vault);
    let refused = replica.0.converge(review.document.clone(), review.device, None).await;
    assert!(refused_as_owned_elsewhere(refused));

    let taking = open_replica(review.data_dir.clone(), &review.repository, &review.vault);
    let taking = Arc::into_inner(taking).unwrap().0.taking_ownership();
    taking.converge(review.document.clone(), review.device, None).await.unwrap();

    replica.0.converge(review.document.clone(), review.device, None).await.unwrap();
    assert_eq!(
        store::team_document_holding(&store, &review.document, &review.scope).unwrap(),
        DocumentHolding::Held
    );
}

#[test]
fn the_relay_follows_the_override_then_the_setting() {
    let account = || Ok(Some("https://account.example.test".to_owned()));
    let chosen = |overridden: Option<&str>, relay| {
        let settings = PresenceSettings {
            relay,
            relay_url: "https://own.example.test".to_owned(),
            ..PresenceSettings::default()
        };
        choose_team_relay(overridden.map(str::to_owned), &settings, account).unwrap()
    };
    assert_eq!(chosen(None, TeamRelay::Account).as_deref(), Some("https://account.example.test"));
    assert_eq!(chosen(None, TeamRelay::Own).as_deref(), Some("https://own.example.test"));
    assert_eq!(chosen(None, TeamRelay::Off), None);
    assert_eq!(
        chosen(Some("http://127.0.0.1:3340"), TeamRelay::Off).as_deref(),
        Some("http://127.0.0.1:3340")
    );
}
