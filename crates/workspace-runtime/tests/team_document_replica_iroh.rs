use std::cell::RefCell;
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::{LeaseService, SystemLeaseClock};
use git_engine::{publish_team_document, read_team_document_updates};
use providers::team_document_iroh::TeamDocumentEndpoint;
use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{DeviceId, DeviceKey, KeyVault, MultiplanDocument, SignedUpdate};
use workspace_runtime::jobs::{GitScheduler, SchedulerLimits};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::presence::PresenceHost;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::team_document_sync::PeerDocumentReplica;

const DOCUMENT: &str = "multiplan-replica-e2e";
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
    Arc::new(PeerDocumentReplica::open(scope, admission, scheduler, gate, data_dir, vault).unwrap())
}

fn side(vault: &MemoryVault, other: &DeviceId, seed_peer: u64, plan: &str, title: &str) -> Side {
    let root = tempfile::tempdir().unwrap();
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).unwrap();
    let repository_text = repository.to_str().unwrap().to_owned();
    let seed = MultiplanDocument::new(seed_peer).unwrap();
    seed.set_title(plan, title).unwrap();
    let key = DeviceKey::load_or_create_marked(vault).unwrap().0;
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
    let merged = MultiplanDocument::new(MERGE_PEER).unwrap();
    for update in read_team_document_updates(repository, DOCUMENT).unwrap().updates {
        merged.merge(&SignedUpdate::open(&update.bytes, DOCUMENT, trusted).unwrap()).unwrap();
    }
    vec![merged.title(SERVER_PLAN).unwrap(), merged.title(CLIENT_PLAN).unwrap()]
}

#[tokio::test]
async fn peer_document_replicas_converge_over_iroh_through_stored_routes() {
    let server_vault = MemoryVault::default();
    let client_vault = MemoryVault::default();
    let server_device = DeviceKey::load_or_create_marked(&server_vault).unwrap().0.device_id();
    let client_device = DeviceKey::load_or_create_marked(&client_vault).unwrap().0.device_id();
    let server = side(&server_vault, &client_device, SERVER_SEED_PEER, SERVER_PLAN, SERVER_TITLE);
    let client = side(&client_vault, &server_device, CLIENT_SEED_PEER, CLIENT_PLAN, CLIENT_TITLE);
    assert_eq!(server.replica.key().device_id(), server_device);
    assert_eq!(client.replica.key().device_id(), client_device);

    let trusted = Arc::clone(&server.replica);
    let presence = Arc::new(PresenceHost::new(server_device, move || trusted.trusted_devices()));
    let endpoint = Arc::new(TeamDocumentEndpoint::bind(server.replica.key(), None).await.unwrap());
    let port = endpoint.bound_sockets().first().unwrap().port();
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let serving = tokio::spawn({
        let endpoint = Arc::clone(&endpoint);
        let replica = Arc::clone(&server.replica);
        async move { endpoint.serve(replica, presence).await }
    });

    client.replica.remember_peer_address(&server_device, address).unwrap();
    let routes = client.replica.peer_routes().unwrap();
    assert_eq!(routes, vec![(server_device, vec![address])]);
    let dialer = TeamDocumentEndpoint::bind(client.replica.key(), None).await.unwrap();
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

    let trusted_hex = trusted_replica.trusted_devices().unwrap();
    assert!(!trusted_hex.is_empty());
    assert_ne!(trusted_scope, untrusted_scope);
    assert!(trusted_hex.contains(&client_device.to_hex()));
    assert!(!untrusted_replica.trusted_devices().unwrap().contains(&client_device.to_hex()));

    let outcomes = sync_against(&untrusted_replica, &client, server_device).await;
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].result.is_err());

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
    let presence = Arc::new(PresenceHost::new(server_device, move || trusted.trusted_devices()));
    let endpoint = Arc::new(TeamDocumentEndpoint::bind(server.key(), None).await.unwrap());
    let port = endpoint.bound_sockets().first().unwrap().port();
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let serving = tokio::spawn({
        let endpoint = Arc::clone(&endpoint);
        let replica = Arc::clone(server);
        async move { endpoint.serve(replica, presence).await }
    });
    let routes = vec![(server_device, vec![address])];
    let dialer = TeamDocumentEndpoint::bind(client.replica.key(), None).await.unwrap();
    let outcomes = dialer.sync_peers(client.replica.as_ref(), DOCUMENT, &routes).await;
    serving.abort();
    outcomes
}

#[test]
fn sync_routes_distinguish_trust_from_missing_addresses_and_allow_relay() {
    let vault = MemoryVault::default();
    let other = DeviceKey::load_or_create_marked(&MemoryVault::default()).unwrap().0.device_id();
    let side = side(&vault, &other, CLIENT_SEED_PEER, CLIENT_PLAN, CLIENT_TITLE);
    assert!(matches!(
        side.replica.sync_routes(None, &[], false),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::PeerAddressUnavailable })
    ));
    assert_eq!(side.replica.sync_routes(None, &[], true).unwrap(), vec![(other, vec![])]);
    assert_eq!(side.replica.sync_routes(Some(other), &[], true).unwrap(), vec![(other, vec![])]);
    let store = store::open_peer_sql_store(&side._root.path().join("data")).unwrap();
    let repository = Path::new(&side.repository);
    let common = git2::Repository::open(repository).unwrap().path().to_path_buf();
    let scope = repository_identity_from_directory(&common).unwrap();
    assert!(store::untrust_device(&store, scope.as_str(), &other.to_hex()).unwrap());
    assert!(matches!(
        side.replica.sync_routes(None, &[], true),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::NoTrustedPeer })
    ));
    assert!(matches!(
        side.replica.sync_routes(Some(other), &[], true),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer })
    ));
}

#[test]
fn local_changes_coalesce_without_sync_snapshot_feedback() {
    use std::time::{Duration, Instant};
    use workspace_runtime::team_document_sync::{
        TEAM_DOCUMENT_SYNC_INTERVAL, TeamDocumentSyncSchedule,
    };
    let root = tempfile::tempdir().unwrap();
    let store = store::open_peer_sql_store(root.path()).unwrap();
    let mut schedule = TeamDocumentSyncSchedule::default();
    let now = Instant::now();
    let head = store::team_document_head(&store, DOCUMENT).unwrap();
    assert!(schedule.due(DOCUMENT, head, now));
    assert!(!schedule.due(DOCUMENT, head, now));
    store::append_team_change_after(&store, DOCUMENT, "first", b"one", head).unwrap();
    let head = store::team_document_head(&store, DOCUMENT).unwrap();
    store::append_team_change_after(&store, DOCUMENT, "second", b"two", head).unwrap();
    let head = store::team_document_head(&store, DOCUMENT).unwrap();
    assert!(schedule.due(DOCUMENT, head, now + Duration::from_secs(1)));
    assert!(!schedule.due(DOCUMENT, head, now + Duration::from_secs(1)));
    store::merge_received_team_snapshot(&store, DOCUMENT, |_| Ok(b"merged".to_vec())).unwrap();
    let merged_head = store::team_document_head(&store, DOCUMENT).unwrap();
    assert_eq!(merged_head, head);
    assert!(!schedule.due(DOCUMENT, merged_head, now + Duration::from_secs(2)));
    assert!(schedule.due(
        DOCUMENT,
        merged_head,
        now + Duration::from_secs(1) + TEAM_DOCUMENT_SYNC_INTERVAL
    ));
    store::merge_team_snapshot(&store, DOCUMENT, |_| Ok(b"local-snapshot".to_vec())).unwrap();
    let local_head = store::team_document_head(&store, DOCUMENT).unwrap();
    assert_ne!(local_head, head);
    assert!(schedule.due(
        DOCUMENT,
        local_head,
        now + TEAM_DOCUMENT_SYNC_INTERVAL + Duration::from_secs(2)
    ));
    store::merge_team_snapshot(&store, DOCUMENT, |_| Ok(b"local-snapshot".to_vec())).unwrap();
    assert_eq!(store::team_document_head(&store, DOCUMENT).unwrap(), local_head);
    store::append_team_change_after(&store, DOCUMENT, "during-sync", b"three", local_head).unwrap();
    assert!(schedule.due(
        DOCUMENT,
        store::team_document_head(&store, DOCUMENT).unwrap(),
        now + TEAM_DOCUMENT_SYNC_INTERVAL + Duration::from_secs(2)
    ));
}
