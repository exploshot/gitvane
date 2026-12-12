use std::cell::RefCell;
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use agents::{LeaseService, SystemLeaseClock};
use git_engine::{publish_team_document, read_team_document_updates};
use providers::team_document_iroh::{Converged, TeamDocumentEndpoint, TeamDocumentReplica};
use shared_errors::Result;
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

struct IrohReplica(Arc<PeerDocumentReplica>);

impl TeamDocumentReplica for IrohReplica {
    async fn converge(&self, document: String, remote: Option<Vec<u8>>) -> Result<Converged> {
        self.0.converge(document, remote).await
    }

    async fn trusted_devices(&self) -> Result<Vec<String>> {
        self.0.trusted_devices()
    }
}

struct Side {
    _root: tempfile::TempDir,
    repository: String,
    replica: Arc<PeerDocumentReplica>,
}

fn trust_each_other(data_dir: &Path, own: &DeviceId, other: &DeviceId) {
    let store = store::open_peer_sql_store(data_dir).unwrap();
    store::trust_device(&store, &own.to_hex()).unwrap();
    store::trust_device(&store, &other.to_hex()).unwrap();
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
    trust_each_other(&data_dir, &own, other);
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&repository).unwrap();
    scope.grant_repository_identity(identity, &repository, GrantSource::UserDialog).unwrap();
    let admission = Arc::new(scope.admit(&repository).unwrap());
    let leases = Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
    let scheduler = GitScheduler::new(SchedulerLimits::default()).unwrap();
    let replica = Arc::new(
        PeerDocumentReplica::open(scope, admission, scheduler, gate, data_dir, vault).unwrap(),
    );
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
        let replica = Arc::new(IrohReplica(Arc::clone(&server.replica)));
        async move { endpoint.serve(replica, presence).await }
    });

    client.replica.remember_peer_address(&server_device, address).unwrap();
    let routes = client.replica.peer_routes().unwrap();
    assert_eq!(routes, vec![(server_device, vec![address])]);
    let dialer = TeamDocumentEndpoint::bind(client.replica.key(), None).await.unwrap();
    let outcomes =
        dialer.sync_peers(&IrohReplica(Arc::clone(&client.replica)), DOCUMENT, &routes).await;

    serving.abort();
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].result.as_ref().unwrap().is_empty());
    let expected = vec![Some(SERVER_TITLE.to_owned()), Some(CLIENT_TITLE.to_owned())];
    let trusted = HashSet::from([server_device, client_device]);
    assert_eq!(merged_titles(&client.repository, &trusted), expected);
    assert_eq!(merged_titles(&server.repository, &trusted), expected);
}
