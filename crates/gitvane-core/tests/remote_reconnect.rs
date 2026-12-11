use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::remote_reconnect::{
    Intents, MAX_PENDING_RECONNECT_EVENTS, QueuePush, RECONNECT_ATTEMPTS, ReconnectQueue,
    ReconnectSupervision, ReconnectTarget, Reservation, catalog_key,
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
use tokio::sync::mpsc;

const FIRST_QUEUE_VALUE: usize = 1;
const OVERFLOW_QUEUE_VALUE: usize = 99;
const WAIT: Duration = Duration::from_secs(30);
const SSH_PORT: u16 = 22;
const LOST_REPOSITORY: &str = "/fixture/repository";
const MOVED_REPOSITORY: &str = "/fixture/moved";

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

fn key(index: usize) -> (String, String) {
    (format!("session-{index}"), format!("incarnation-{index}"))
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

#[test]
fn reconnect_queue_caps_pending_events_and_releases_rejected_reservations() {
    let (queue, mut receiver) = ReconnectQueue::new();
    let first_key = key(0);
    assert!(matches!(queue.reserve(&first_key), Reservation::Reserved));
    assert!(matches!(
        queue.push_reserved(first_key.clone(), FIRST_QUEUE_VALUE),
        QueuePush::Enqueued
    ));
    assert!(matches!(queue.reserve(&first_key), Reservation::Duplicate));
    let mut enqueued = 1;
    for index in 1..MAX_PENDING_RECONNECT_EVENTS {
        let pending_key = key(index);
        assert!(matches!(queue.reserve(&pending_key), Reservation::Reserved));
        assert!(matches!(queue.push_reserved(pending_key, index), QueuePush::Enqueued));
        enqueued += 1;
    }
    assert_eq!(enqueued, MAX_PENDING_RECONNECT_EVENTS);
    assert!(queue.pending_len() >= enqueued);
    assert_eq!(queue.pending_len(), MAX_PENDING_RECONNECT_EVENTS);
    let overflow_key = ("overflow-session".to_owned(), "overflow-incarnation".to_owned());
    assert!(matches!(queue.reserve(&overflow_key), Reservation::Full));
    assert_eq!(queue.pending_len(), MAX_PENDING_RECONNECT_EVENTS);
    let (received_key, first_value) = receiver.try_recv().unwrap();
    assert_eq!(received_key, first_key);
    assert_eq!(first_value, FIRST_QUEUE_VALUE);
    queue.release(&first_key);
    queue.promote_deferred();
    assert!(matches!(queue.reserve(&overflow_key), Reservation::Reserved));
    assert!(matches!(
        queue.push_reserved(overflow_key.clone(), OVERFLOW_QUEUE_VALUE),
        QueuePush::Enqueued
    ));
    let mut received = 1;
    let mut overflow_received = false;
    while let Ok((delivered_key, value)) = receiver.try_recv() {
        received += 1;
        overflow_received |= value == OVERFLOW_QUEUE_VALUE;
        queue.release(&delivered_key);
        queue.promote_deferred();
    }
    assert_eq!(received, enqueued + 1);
    assert!(overflow_received);
    let weak = queue.downgrade();
    drop(queue);
    assert!(!weak.is_open());
    assert!(matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)));
}

#[test]
fn reconnect_queue_emits_disconnect_when_reservation_cap_is_reached() {
    let (queue, _receiver) = ReconnectQueue::<()>::new();
    let mut reserved = 0;
    for index in 0..MAX_PENDING_RECONNECT_EVENTS {
        if matches!(queue.reserve(&key(index)), Reservation::Reserved) {
            reserved += 1;
        }
    }
    assert!(reserved >= 1);
    assert_eq!(reserved, MAX_PENDING_RECONNECT_EVENTS);
    let overflow_key = ("overflow-session".to_owned(), "overflow-incarnation".to_owned());
    let mut emitted = Vec::new();
    let reservation = queue.reserve_or_emit(&overflow_key, "disconnect", |event| {
        emitted.push(event);
        Ok(())
    });
    assert!(matches!(reservation, Ok(None)));
    assert_eq!(emitted, ["disconnect"]);
    let duplicate = queue.reserve_or_emit(&key(0), "duplicate", |event| {
        emitted.push(event);
        Ok(())
    });
    assert!(matches!(duplicate, Ok(None)));
    assert_eq!(emitted, ["disconnect"]);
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
async fn reconnect_that_changes_endpoint_reports_the_new_endpoint() {
    let moved = catalog("fixture-session-moved", "incarnation-moved", MOVED_REPOSITORY);
    let target = ScriptedTarget::new(vec![Ok(moved)]);
    let mut supervised = supervised(&target);
    supervised.hub.publish(&supervised.lost).unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.push(next_event(&mut supervised.observed).await);
    }
    assert!(seen.len() >= 3);
    let RemoteRepositoryEventKind::Reconnected { catalog } = seen[2].event() else {
        panic!("third event is not Reconnected");
    };
    let new_endpoints: Vec<_> = catalog.repositories().iter().map(|r| r.endpoint()).collect();
    assert_eq!(new_endpoints.len(), 1);
    assert_ne!(new_endpoints[0], seen[2].endpoint());
}

#[tokio::test(start_paused = true)]
async fn exhausted_reconnect_republishes_the_original_disconnect() {
    let failures = (0..RECONNECT_ATTEMPTS)
        .map(|_| Err(RemoteConnectError::Exited { phase: RemoteConnectPhase::Launch, code: None }))
        .collect();
    let target = ScriptedTarget::new(failures);
    let mut supervised = supervised(&target);
    supervised.hub.publish(&supervised.lost).unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        seen.push(next_event(&mut supervised.observed).await);
    }
    assert!(seen.len() >= 3);
    assert!(matches!(seen[1].event(), RemoteRepositoryEventKind::Reconnecting));
    assert!(matches!(seen[2].event(), RemoteRepositoryEventKind::Disconnected { .. }));
    assert_eq!(target.calls.load(Ordering::SeqCst), RECONNECT_ATTEMPTS);
}

#[tokio::test(start_paused = true)]
async fn loss_without_a_registered_intent_passes_through_unannounced() {
    let target = ScriptedTarget::new(Vec::new());
    let hub = RepositoryEventHub::default();
    let mut observed = hub.subscribe_channel();
    let _supervision = ReconnectSupervision::start(
        &tokio::runtime::Handle::current(),
        hub.clone(),
        Arc::default(),
        Arc::clone(&target) as Arc<dyn ReconnectTarget>,
    );
    let unregistered =
        lost_event(&catalog("fixture-session-lost", "incarnation-lost", LOST_REPOSITORY));
    hub.publish(&unregistered).unwrap();
    let received = next_event(&mut observed).await;
    assert!(matches!(received.event(), RemoteRepositoryEventKind::Disconnected { .. }));
    assert!(observed.events.try_recv().is_err());
    assert_eq!(target.calls.load(Ordering::SeqCst), 0);
}
