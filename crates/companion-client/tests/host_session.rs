use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use companion_client::{
    CompanionClient, ConnectionState, DeviceId, DeviceKey, KeyVault, PairedHost, PairingLink,
};
use gitvane_core::companion::{CompanionHost, DeviceRoutesSource, PairingStage, revoke_companion};
use gitvane_core::provider_environment::ProviderEnvironment;
use providers::companion_iroh::CompanionService;
use providers::team_document_iroh::TeamDocumentEndpoint;
use providers::transport::SpendCaller;
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{CompanionAction, CompanionDevice, CompanionOutcome};
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::SqlStore;
use tokio::runtime::{Builder, Runtime};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const LAN_ADDRESS: ([u8; 4], u16) = ([192, 168, 1, 4], 4433);
const PHONE: &str = "Phone";
const NOTICED_WITHIN: Duration = Duration::from_secs(10);
const RECONNECTED_WITHIN: Duration = Duration::from_secs(10);
const WAIT_SKIPPED_WITHIN: Duration = Duration::from_secs(3);
const SLOW_FOR: Duration = Duration::from_millis(2200);
const QUIET: Duration = Duration::from_secs(3);
const FROZEN_AFTER: Duration = Duration::from_millis(200);
const CHANGES: usize = 20;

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

struct Desktop {
    _directory: tempfile::TempDir,
    repository: tempfile::TempDir,
    store: Arc<SqlStore>,
    host: Arc<CompanionHost>,
    endpoint: Arc<TeamDocumentEndpoint>,
    node: DeviceId,
    address: SocketAddr,
}

async fn desktop() -> Desktop {
    let directory = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    test_support::git(repository.path(), &["init", "-b", "main"]);
    test_support::write_file(repository.path(), "notes.txt", "new\n");
    let store = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let session = Arc::new(
        DashboardSession::open(
            Arc::clone(&store),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
        .unwrap(),
    );
    session.open_repository(repository.path().to_path_buf()).await.unwrap();
    let providers = ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::Cli).unwrap();
    let key = device_key();
    let endpoint = Arc::new(TeamDocumentEndpoint::bind(&key, None).await.unwrap());
    let port = endpoint.bound_sockets().first().unwrap().port();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let node = key.device_id();
    let routes: DeviceRoutesSource =
        Arc::new(move || Box::pin(async move { Ok((node, None, vec![address])) }));
    let host = Arc::new(CompanionHost::new(
        session,
        Arc::new(|| Err(Error::Validation { reason: "no run host".to_owned() })),
        Arc::new(providers),
        routes,
    ));
    let service: Arc<dyn CompanionService> = Arc::<CompanionHost>::clone(&host);
    endpoint.accept_companions(Arc::clone(&service));
    let served = Arc::clone(&endpoint);
    tokio::spawn(async move { served.serve_companions(service).await });
    Desktop { _directory: directory, repository, store, host, endpoint, node, address }
}

struct Computer {
    runtime: Option<Runtime>,
    desktop: Desktop,
}

impl Drop for Computer {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl Computer {
    async fn start() -> Self {
        let runtime = Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let desktop = runtime.spawn(desktop()).await.unwrap();
        Self { runtime: Some(runtime), desktop }
    }

    fn freeze(&self) -> mpsc::Sender<()> {
        let (thaw, frozen) = mpsc::channel();
        self.runtime.as_ref().unwrap().spawn(async move { frozen.recv().is_err() });
        thaw
    }

    async fn offer(&self) -> (PairingLink, PairingStage) {
        let Desktop { host, endpoint, node, address, .. } = &self.desktop;
        let shown = host.open_pairing(node, None, vec![SocketAddr::from(LAN_ADDRESS)]).unwrap();
        endpoint.accept_companions(Arc::<CompanionHost>::clone(host));
        let mut scanned = PairingLink::parse(&shown.url().unwrap()).unwrap();
        assert!(scanned == shown);
        scanned.addresses = vec![*address];
        (scanned, PairingStage::Scan(shown))
    }

    async fn waiting(&self, scan: &PairingStage) -> CompanionDevice {
        match self.desktop.host.next_pairing(Some(scan)).await {
            Some(PairingStage::Confirm(phone)) => phone,
            stage => panic!("no phone waits: {stage:?}"),
        }
    }

    fn remember(&self, key: &DeviceKey) -> PairedHost {
        let phone = CompanionDevice {
            id: key.device_id().to_hex(),
            fingerprint: key.device_id().fingerprint(),
            name: PHONE.to_owned(),
            paired_at_ms: 1,
            last_active_ms: None,
            capabilities: BTreeSet::new(),
        };
        store::pair_companion_device(&self.desktop.store, &phone).unwrap();
        self.stored_host()
    }

    fn stored_host(&self) -> PairedHost {
        PairedHost {
            node: self.desktop.node.to_hex(),
            relay: None,
            relay_pinned: false,
            addresses: vec![self.desktop.address],
        }
    }
}

fn link_host(link: &PairingLink) -> PairedHost {
    PairedHost {
        node: link.node.clone(),
        relay: link.relay.clone(),
        relay_pinned: false,
        addresses: link.addresses.clone(),
    }
}

async fn reach(client: &CompanionClient, wanted: ConnectionState) {
    loop {
        match client.next_state().await {
            Some(state) if state == wanted => return,
            Some(_) => continue,
            None => panic!("connection closed while waiting for {wanted:?}"),
        }
    }
}

fn refused<T>(outcome: Result<T>, reason: CompanionRejection) {
    assert_eq!(outcome.err().unwrap().code(), Error::Companion { reason }.code());
}

#[tokio::test]
async fn a_confirmed_phone_reads_and_acts_until_it_is_revoked() {
    let computer = Computer::start().await;
    let Desktop { repository, store, host, .. } = &computer.desktop;
    let key = device_key();

    let (link, shown) = computer.offer().await;
    let client = CompanionClient::new(key.secret_bytes(), link_host(&link)).unwrap();
    client.pair(link.secret.clone(), PHONE.to_owned()).await.unwrap();
    let phone = computer.waiting(&shown).await;
    assert_eq!(phone.fingerprint, key.device_id().fingerprint());
    let (confirmed, paired) =
        tokio::join!(host.confirm_pairing(&phone.id), client.pairing_answer());
    confirmed.unwrap();
    let paired = paired.unwrap();
    assert!(paired.capabilities.is_empty());

    client.start();
    reach(&client, ConnectionState::Connected).await;

    let device = client.next_address().await.unwrap();
    assert_eq!(device.capabilities, paired.capabilities);
    assert!(device.addresses.is_empty());

    let repositories = client.repositories().await.unwrap();
    assert_eq!(repositories.len(), 1);
    let name = repository.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(repositories[0].name, name);
    let status = client.status(repositories[0].id.clone()).await.unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].path, "notes.txt");
    refused(client.status("other".to_owned()).await, CompanionRejection::RepositoryUnknown);
    refused(client.pending_tool_calls().await, CompanionRejection::CapabilityMissing);

    let run_id = AgentRunId::generate().unwrap();
    let cancel = CompanionAction::CancelRun { run_id, revision: 1 };
    let kept = [1_u64, 2_u64];
    for sequence in kept {
        refused(client.act(sequence, cancel.clone()).await, CompanionRejection::CapabilityMissing);
    }
    let (actions, _) = client.actions().await.unwrap();
    let mut logged: Vec<_> = actions.iter().map(|record| record.sequence).collect();
    logged.sort_unstable();
    assert_eq!(logged, kept);
    let failed = |outcome: &CompanionOutcome| matches!(outcome, CompanionOutcome::Failed { .. });
    assert!(actions.iter().all(|record| failed(&record.outcome)));

    let watch = client.watch_run(AgentRunId::generate().unwrap()).await.unwrap();
    assert!(client.next_run_event(watch).await.is_err());
    assert_eq!(client.next_run_event(watch).await.unwrap(), None);
    client.end_watch(watch);
    assert_eq!(client.next_run_event(watch).await.unwrap(), None);

    revoke_companion(store, &phone.id).unwrap();
    reach(&client, ConnectionState::NotPaired).await;
    refused(client.repositories().await, CompanionRejection::NotPaired);
    client.resume();
    reach(&client, ConnectionState::NotPaired).await;
}

#[tokio::test]
async fn a_declined_phone_a_false_computer_and_an_unknown_phone_are_refused() {
    let computer = Computer::start().await;
    let key = device_key();

    let (link, shown) = computer.offer().await;
    let declined = CompanionClient::new(key.secret_bytes(), link_host(&link)).unwrap();
    declined.pair(link.secret.clone(), PHONE.to_owned()).await.unwrap();
    let phone = computer.waiting(&shown).await;
    computer.desktop.host.decline_pairing(&phone.id).unwrap();
    refused(declined.pairing_answer().await, CompanionRejection::PairingRefused);

    let (mut elsewhere_link, _shown) = computer.offer().await;
    elsewhere_link.node = device_key().device_id().to_hex();
    let elsewhere = CompanionClient::new(key.secret_bytes(), link_host(&elsewhere_link)).unwrap();
    let error =
        elsewhere.pair(elsewhere_link.secret.clone(), PHONE.to_owned()).await.err().unwrap();
    assert!(matches!(error, Error::Transport { cause: TransportCause::HostKey, .. }));

    let unknown = CompanionClient::new(key.secret_bytes(), computer.stored_host()).unwrap();
    unknown.start();
    reach(&unknown, ConnectionState::NotPaired).await;
    assert!(store::list_companion_devices(&computer.desktop.store).unwrap().is_empty());
}

#[tokio::test]
async fn a_computer_that_stops_answering_is_noticed_and_reached_again() {
    let computer = Computer::start().await;
    let key = device_key();
    let stored = computer.remember(&key);
    let client = CompanionClient::new(key.secret_bytes(), stored).unwrap();
    client.start();
    reach(&client, ConnectionState::Connected).await;

    let thaw = computer.freeze();
    let lost = client.next_state().await.unwrap();
    assert!(matches!(lost, ConnectionState::Silent | ConnectionState::Unreachable));
    drop(thaw);
    reach(&client, ConnectionState::Connected).await;
    assert_eq!(client.repositories().await.unwrap().len(), 1);

    client.suspend();
    refused(client.repositories().await, CompanionRejection::NotConnected);
    client.resume();
    reach(&client, ConnectionState::Connected).await;
    assert_eq!(client.repositories().await.unwrap().len(), 1);

    client.close();
    assert_eq!(client.next_state().await, None);
    assert_eq!(client.next_address().await, None);
}

#[tokio::test]
async fn a_changed_network_is_checked_at_once_and_reached_again() {
    let computer = Computer::start().await;
    let key = device_key();
    let stored = computer.remember(&key);
    let client = CompanionClient::new(key.secret_bytes(), stored).unwrap();
    client.start();
    reach(&client, ConnectionState::Connected).await;

    for _ in 0..CHANGES {
        client.network_changed();
    }
    assert!(tokio::time::timeout(QUIET, client.next_state()).await.is_err());
    assert_eq!(client.repositories().await.unwrap().len(), 1);

    let thaw = computer.freeze();
    tokio::time::sleep(FROZEN_AFTER).await;
    client.network_changed();
    let next = tokio::time::timeout(NOTICED_WITHIN, client.next_state()).await.unwrap();
    assert_eq!(next, Some(ConnectionState::Connecting));
    drop(thaw);
    client.network_changed();
    tokio::time::timeout(RECONNECTED_WITHIN, reach(&client, ConnectionState::Connected))
        .await
        .unwrap();
    assert_eq!(client.repositories().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_changed_network_ends_the_wait_between_attempts() {
    let computer = Computer::start().await;
    let key = device_key();
    let stored = computer.remember(&key);
    let client = CompanionClient::new(key.secret_bytes(), stored).unwrap();
    client.start();
    reach(&client, ConnectionState::Connected).await;

    let thaw = computer.freeze();
    let mut failures = 0;
    while failures < 3 {
        match client.next_state().await.unwrap() {
            ConnectionState::Silent | ConnectionState::Unreachable => failures += 1,
            _ => continue,
        }
    }
    drop(thaw);
    client.network_changed();
    tokio::time::timeout(WAIT_SKIPPED_WITHIN, reach(&client, ConnectionState::Connected))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_slow_computer_with_an_open_request_keeps_its_connection() {
    let computer = Computer::start().await;
    let key = device_key();
    let stored = computer.remember(&key);
    let client = CompanionClient::new(key.secret_bytes(), stored).unwrap();
    client.start();
    reach(&client, ConnectionState::Connected).await;

    let thaw = computer.freeze();
    tokio::time::sleep(FROZEN_AFTER).await;
    let (answered, ()) = tokio::join!(client.repositories(), async {
        client.network_changed();
        tokio::time::sleep(SLOW_FOR).await;
        drop(thaw);
    });
    assert_eq!(answered.unwrap().len(), 1);
    assert!(tokio::time::timeout(QUIET, client.next_state()).await.is_err());
}

#[tokio::test]
async fn a_computer_whose_store_closes_is_marked_host_failed() {
    let computer = Computer::start().await;
    let key = device_key();
    let stored = computer.remember(&key);
    let client = CompanionClient::new(key.secret_bytes(), stored).unwrap();
    client.start();
    reach(&client, ConnectionState::Connected).await;

    computer.desktop.store.close().await.unwrap();
    let failed = client.next_state().await.unwrap();
    assert_eq!(failed, ConnectionState::HostFailed);
    refused(client.repositories().await, CompanionRejection::NotConnected);
}

#[test]
fn only_a_whole_version_one_link_is_taken() {
    let node = "a".repeat(64);
    let secret = "b".repeat(64);
    let link =
        format!("gitvane://pair?v=1&node={node}&secret={secret}&name=Desk&addr=10.0.0.2:4433");
    let parsed = PairingLink::parse(&link).unwrap();
    assert_eq!(parsed.host, "Desk");
    assert!(!format!("{parsed:?}").contains(&secret));

    refused(PairingLink::parse(&link.replace("v=1", "v=2")), CompanionRejection::LinkUnsupported);
    let broken = [
        link.replace("gitvane://pair", "https://pair"),
        link.replace("v=1&", ""),
        link.replace("&addr=10.0.0.2:4433", ""),
        link.replace("name=Desk", "name="),
        link.replace(&node, "a"),
        link.replace(&secret, "B"),
        format!("{link}&secret={secret}"),
        format!("{link}&extra=1"),
        format!("{link}&relay=file:///etc"),
        link.clone() + &"&addr=10.0.0.2:4433".repeat(4),
        format!("{link}&relay=https://{}", "r".repeat(2048)),
    ];
    for text in broken {
        refused(PairingLink::parse(&text), CompanionRejection::LinkInvalid);
    }
}

#[test]
fn a_pinned_relay_stays_when_the_computer_names_another() {
    for (relay_pinned, kept) in [(true, "https://own.example"), (false, "https://other.example")] {
        let mut host = PairedHost {
            node: "node".to_owned(),
            relay: Some("https://own.example".to_owned()),
            relay_pinned,
            addresses: Vec::new(),
        };
        host.learn(Some("https://other.example"), &[SocketAddr::from(LAN_ADDRESS)]);
        assert_eq!(host.relay.as_deref(), Some(kept));
        assert_eq!(host.addresses, [SocketAddr::from(LAN_ADDRESS)]);
    }
}
