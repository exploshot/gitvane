use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::remote_reconnect::{
    Intents, RECONNECT_MAX_DELAY, ReconnectSupervision, ReconnectTarget, catalog_key, reconnectable,
};
use gitvane_core::remote_reopen::SessionFuture;
use gitvane_core::remote_repository_events::{RepositoryEventHub, RepositoryEvents};
use shared_errors::{RemoteConnectError, RemoteConnectPhase};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_connect::{
    RemoteConnectIntent, RemoteConnectionCatalog, RemoteDisconnectReason, RemoteRepositoryEvent,
    RemoteRepositoryEventKind,
};
use shared_types::remote_protocol::{
    HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
    RemoteIncarnationId, RemoteSessionId, ServerWelcome,
};
const WAIT: Duration = Duration::from_secs(30);
const SSH_PORT: u16 = 22;
const LOST_REPOSITORY: &str = "/fixture/repository";

fn text(value: &str) -> ProtocolText {
    ProtocolText::try_from(value.to_owned()).unwrap()
}

fn catalog(session: &str, incarnation: &str, path: &str) -> RemoteConnectionCatalog {
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-nonce-0001".to_owned()).unwrap(),
        session_id: RemoteSessionId::try_from(session.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(incarnation.to_owned()).unwrap(),
        daemon_version: text("0.1.0"),
        request_bytes: 4096,
        response_bytes: 4096,
    };
    let grants = RepositoryGrants {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CatalogMethod::RepositoryGrants,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        host_grant_id: RemoteGrantId::try_from(format!("{session}-host-grant")).unwrap(),
        repositories: vec![GrantedRepository {
            grant_id: RemoteGrantId::try_from(format!("{session}-grant")).unwrap(),
            label: text("Fixture repository"),
            repository_path: path.to_owned(),
        }],
    };
    RemoteConnectionCatalog::from_authenticated(&welcome, &grants, &text("0.1.0")).unwrap()
}

fn intent() -> RemoteConnectIntent {
    RemoteConnectIntent::new(
        "fixture.example.test".to_owned(),
        None,
        SSH_PORT,
        text("Fixture repository"),
        LOST_REPOSITORY.to_owned(),
    )
    .unwrap()
}

fn lost_event(catalog: &RemoteConnectionCatalog) -> RemoteRepositoryEvent {
    let mut events = catalog.disconnected(RemoteDisconnectReason::TransportLost, None);
    assert_eq!(events.len(), 1);
    events.remove(0)
}

type Script = Mutex<Vec<Result<RemoteConnectionCatalog, RemoteConnectError>>>;

struct ScriptedTarget {
    calls: AtomicUsize,
    script: Script,
}

impl ScriptedTarget {
    fn new(script: Vec<Result<RemoteConnectionCatalog, RemoteConnectError>>) -> Arc<Self> {
        Arc::new(Self { calls: AtomicUsize::new(0), script: Mutex::new(script) })
    }
}

impl ReconnectTarget for ScriptedTarget {
    fn reconnect<'a>(
        &'a self,
        _event: &'a RemoteRepositoryEvent,
        _intent: RemoteConnectIntent,
    ) -> SessionFuture<'a, RemoteConnectionCatalog> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let next = self.script.lock().unwrap().remove(0);
        Box::pin(async move { next })
    }
}

struct Supervised {
    hub: RepositoryEventHub,
    observed: RepositoryEvents,
    lost: RemoteRepositoryEvent,
    _supervision: ReconnectSupervision,
}

fn supervised(target: &Arc<ScriptedTarget>) -> Supervised {
    let hub = RepositoryEventHub::default();
    let observed = hub.subscribe_channel();
    let original = catalog("fixture-session-lost", "incarnation-lost", LOST_REPOSITORY);
    let intents: Intents = Arc::new(Mutex::new(HashMap::new()));
    intents.lock().unwrap().insert(catalog_key(&original), intent());
    let supervision = ReconnectSupervision::start(
        &tokio::runtime::Handle::current(),
        hub.clone(),
        intents,
        Arc::clone(target) as Arc<dyn ReconnectTarget>,
    );
    Supervised { hub, observed, lost: lost_event(&original), _supervision: supervision }
}

async fn next_event(observed: &mut RepositoryEvents) -> RemoteRepositoryEvent {
    tokio::time::timeout(WAIT, observed.events.recv()).await.unwrap().unwrap()
}

#[tokio::test(start_paused = true)]
async fn transport_loss_announces_reconnecting_then_reconnected() {
    let recovered = catalog("fixture-session-lost", "incarnation-recovered", LOST_REPOSITORY);
    let target = ScriptedTarget::new(vec![Ok(recovered)]);
    let mut supervised = supervised(&target);
    supervised.hub.publish(&supervised.lost).unwrap();
    let mut kinds = Vec::new();
    for _ in 0..3 {
        kinds.push(next_event(&mut supervised.observed).await);
    }
    assert!(kinds.len() >= 3);
    assert!(matches!(kinds[0].event(), RemoteRepositoryEventKind::Disconnected { .. }));
    assert!(matches!(kinds[1].event(), RemoteRepositoryEventKind::Reconnecting));
    assert!(matches!(kinds[2].event(), RemoteRepositoryEventKind::Reconnected { .. }));
    assert_eq!(target.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_refused_sign_in_says_why_and_is_not_tried_again() {
    let refused =
        RemoteConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Authentication };
    let target = ScriptedTarget::new(vec![Err(refused)]);
    let mut supervised = supervised(&target);
    supervised.hub.publish(&supervised.lost).unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.push(next_event(&mut supervised.observed).await);
    }
    assert!(seen.len() >= 3);
    assert!(matches!(seen[2].event(), RemoteRepositoryEventKind::ReconnectFailed { .. }));
    tokio::time::sleep(RECONNECT_MAX_DELAY * 3).await;
    assert_eq!(target.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_helper_still_holding_its_data_is_tried_again() {
    let busy = RemoteConnectError::Protocol(shared_errors::Error::OwnedRemoteDataBusy);
    assert!(reconnectable(&busy));
}
