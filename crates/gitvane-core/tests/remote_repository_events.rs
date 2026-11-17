use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::remote_repository_events::RepositoryEventHub;
use shared_errors::RemoteConnectError;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_connect::{
    RemoteConnectionCatalog, RemoteDisconnectReason, RemoteRepositoryEvent,
    RemoteRepositoryEventKind,
};
use shared_types::remote_protocol::{
    HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
    RemoteIncarnationId, RemoteSessionId, ServerWelcome,
};

const SUBSCRIBERS: usize = 3;

fn text(value: &str) -> ProtocolText {
    ProtocolText::try_from(value.to_owned()).unwrap()
}

fn disconnected_event() -> RemoteRepositoryEvent {
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-nonce-0001".to_owned()).unwrap(),
        session_id: RemoteSessionId::try_from("fixture-session-0001".to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation-0001".to_owned()).unwrap(),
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
        host_grant_id: RemoteGrantId::try_from("fixture-host-grant-0001".to_owned()).unwrap(),
        repositories: vec![GrantedRepository {
            grant_id: RemoteGrantId::try_from("fixture-grant-0001".to_owned()).unwrap(),
            label: text("Fixture repository"),
            repository_path: "/fixture/repository".to_owned(),
        }],
    };
    let catalog =
        RemoteConnectionCatalog::from_authenticated(&welcome, &grants, &text("0.1.0")).unwrap();
    let mut events = catalog.disconnected(RemoteDisconnectReason::TransportLost, None);
    assert_eq!(events.len(), 1);
    events.remove(0)
}

#[test]
fn every_subscriber_receives_each_published_event() {
    let hub = RepositoryEventHub::default();
    let delivered = Arc::new(AtomicUsize::new(0));
    let subscriptions: Vec<_> = (0..SUBSCRIBERS)
        .map(|_| {
            let delivered = Arc::clone(&delivered);
            hub.subscribe(Arc::new(move |_| {
                delivered.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }))
        })
        .collect();
    assert_eq!(subscriptions.len(), SUBSCRIBERS);
    assert_eq!(hub.subscriber_count(), SUBSCRIBERS);
    hub.publish(&disconnected_event()).unwrap();
    assert_eq!(delivered.load(Ordering::SeqCst), SUBSCRIBERS);
}

#[test]
fn dropping_a_subscription_stops_delivery() {
    let hub = RepositoryEventHub::default();
    let mut kept = hub.subscribe_channel();
    let dropped = hub.subscribe_channel();
    assert_eq!(hub.subscriber_count(), 2);
    drop(dropped);
    assert_eq!(hub.subscriber_count(), 1);
    hub.publish(&disconnected_event()).unwrap();
    let received = kept.events.try_recv().unwrap();
    assert!(matches!(received.event(), RemoteRepositoryEventKind::Disconnected { .. }));
    assert!(kept.events.try_recv().is_err());
}

#[test]
fn a_failing_subscriber_does_not_starve_the_others() {
    let hub = RepositoryEventHub::default();
    hub.subscribe_for_life(Arc::new(|_| Err(RemoteConnectError::SupervisorStopped)));
    let mut healthy = hub.subscribe_channel();
    let outcome = hub.publish(&disconnected_event());
    assert!(matches!(outcome, Err(RemoteConnectError::SupervisorStopped)));
    assert!(healthy.events.try_recv().is_ok());
}
