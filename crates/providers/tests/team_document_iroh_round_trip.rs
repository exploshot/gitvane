use git_engine::{SkippedTeamDocumentRef, publish_team_document, read_team_document_updates};
use git2::{Repository, Signature};
use providers::team_document_iroh::{
    Converged, PresenceExchange, TeamDocumentEndpoint, TeamDocumentReplica,
};
use shared_errors::{Result, TeamDocumentRejection};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use team_docs::{DeviceId, DeviceKey, GraphDocument, KeyVault};

const DOCUMENT: &str = "doc-1";
const SERVER_NODE: &str = "server-node";
const CLIENT_NODE: &str = "client-node";
const SERVER_PEER: u64 = 1;
const CLIENT_PEER: u64 = 2;
const MERGE_PEER: u64 = 3;
const FOREIGN_REF_PEER: &str = "00000000000000ff";

struct MemoryVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }
}

fn device_key() -> DeviceKey {
    DeviceKey::load_or_create_marked(&MemoryVault(Mutex::new(None))).unwrap().0
}

struct GitReplica {
    path: String,
    peer: u64,
    trusted: Vec<String>,
}

fn peer_ref(peer: u64) -> String {
    format!("{peer:016x}")
}

impl PresenceExchange for GitReplica {
    fn trusted_devices(&self) -> Result<Vec<String>> {
        Ok(self.trusted.clone())
    }

    fn outgoing(&self, _document: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    fn reply(&self, _document: &str) -> Result<Vec<u8>> {
        Ok(Vec::new())
    }

    fn receive(&self, _document: &str, _from: &DeviceId, _payload: &[u8]) -> Result<()> {
        Ok(())
    }
}

impl TeamDocumentReplica for GitReplica {
    async fn converge(&self, document: String, remote: Option<Vec<u8>>) -> Result<Converged> {
        let merged = GraphDocument::new(self.peer)?;
        let reads = read_team_document_updates(&self.path, &document)?;
        for update in &reads.updates {
            merged.merge(&update.bytes)?;
        }
        if let Some(remote) = remote {
            merged.merge(&remote)?;
        }
        let snapshot = merged.snapshot()?;
        publish_team_document(&self.path, &document, &peer_ref(self.peer), &snapshot)?;
        Ok(Converged { snapshot, skipped: reads.skipped })
    }

    async fn trusted_devices(&self) -> Result<Vec<String>> {
        Ok(self.trusted.clone())
    }
}

fn seeded_repository(peer: u64, node: &str) -> (tempfile::TempDir, String) {
    let directory = tempfile::tempdir().unwrap();
    Repository::init(directory.path()).unwrap();
    let path = directory.path().to_str().unwrap().to_owned();
    let document = GraphDocument::new(peer).unwrap();
    document.add_node(node).unwrap();
    publish_team_document(&path, DOCUMENT, &peer_ref(peer), &document.snapshot().unwrap()).unwrap();
    (directory, path)
}

fn plant_foreign_ref(path: &str) -> String {
    let repository = Repository::open(path).unwrap();
    let tree = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree).unwrap();
    let signature = Signature::now("test", "test@localhost").unwrap();
    let commit = repository.commit(None, &signature, &signature, "foreign", &tree, &[]).unwrap();
    let ref_name = format!("refs/gitvane/team/{DOCUMENT}/{FOREIGN_REF_PEER}");
    repository.reference(&ref_name, commit, false, "foreign").unwrap();
    ref_name
}

fn merged_nodes(path: &str) -> Vec<String> {
    let merged = GraphDocument::new(MERGE_PEER).unwrap();
    for update in read_team_document_updates(path, DOCUMENT).unwrap().updates {
        merged.merge(&update.bytes).unwrap();
    }
    let mut nodes = merged.nodes();
    nodes.sort();
    nodes
}

#[tokio::test]
async fn iroh_round_trip_converges_both_repositories_and_reports_skipped_refs() {
    let (_server_directory, server_path) = seeded_repository(SERVER_PEER, SERVER_NODE);
    let (_client_directory, client_path) = seeded_repository(CLIENT_PEER, CLIENT_NODE);
    let foreign_ref = plant_foreign_ref(&client_path);
    let server_key = device_key();
    let client_key = device_key();
    let server_device = server_key.device_id();
    let client_device = client_key.device_id();
    let server_replica = Arc::new(GitReplica {
        path: server_path.clone(),
        peer: SERVER_PEER,
        trusted: vec![client_device.to_hex()],
    });
    let client_replica = GitReplica {
        path: client_path.clone(),
        peer: CLIENT_PEER,
        trusted: vec![server_device.to_hex()],
    };
    let server = Arc::new(TeamDocumentEndpoint::bind(&server_key, None).await.unwrap());
    let port = server.bound_sockets().first().unwrap().port();
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let serving = tokio::spawn({
        let server = Arc::clone(&server);
        async move { server.serve(Arc::clone(&server_replica), server_replica).await }
    });
    let client = TeamDocumentEndpoint::bind(&client_key, None).await.unwrap();

    let skipped =
        client.sync_with(&client_replica, DOCUMENT, &server_device, &[address]).await.unwrap();

    serving.abort();
    assert_eq!(
        skipped,
        vec![SkippedTeamDocumentRef {
            ref_name: foreign_ref,
            peer: Some(FOREIGN_REF_PEER.to_owned()),
            reason: TeamDocumentRejection::InvalidEntry,
            cause: None,
        }]
    );
    let expected = vec![CLIENT_NODE.to_owned(), SERVER_NODE.to_owned()];
    assert_eq!(merged_nodes(&client_path), expected);
    assert_eq!(merged_nodes(&server_path), expected);
}

#[tokio::test]
async fn relay_only_target_carries_the_configured_rendezvous_url() {
    let key = device_key();
    let relay = "http://127.0.0.1:3340";
    let endpoint = TeamDocumentEndpoint::bind(&key, Some(relay)).await.unwrap();
    let peer = device_key().device_id();
    let target = endpoint.target(peer.to_hex().parse().unwrap(), &[]);
    assert_eq!(target.id.as_bytes(), peer.as_bytes());
    assert_eq!(
        target.relay_urls().map(ToString::to_string).collect::<Vec<_>>(),
        vec![format!("{relay}/")]
    );
    assert_eq!(target.ip_addrs().count(), 0);
    endpoint.close().await;
}

#[tokio::test]
async fn a_trusted_peer_without_addresses_or_relay_has_a_route_error() {
    let own = device_key();
    let peer = device_key().device_id();
    let replica =
        GitReplica { path: String::new(), peer: CLIENT_PEER, trusted: vec![peer.to_hex()] };
    let endpoint = TeamDocumentEndpoint::bind(&own, None).await.unwrap();
    assert!(matches!(
        endpoint.sync_with(&replica, DOCUMENT, &peer, &[]).await,
        Err(shared_errors::Error::TeamDocument {
            reason: TeamDocumentRejection::PeerAddressUnavailable
        })
    ));
    endpoint.close().await;
}
