use super::*;
use crate::remote_connections::tests::{service_connector, service_window};
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_protocol::RpcResponse;
use std::time::Duration;
use tokio::sync::Notify;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const WAIT: Duration = Duration::from_secs(20);
const STILL_PENDING: Duration = Duration::from_millis(50);
fn intent() -> RemoteConnectIntent {
    decode_remote_connect_intent(br#"{"schemaVersion":1,"host":"fixture.example.test","port":22,"repository":{"label":"Remote fixture","path":"/fixture/repository"}}"#).unwrap()
}
fn refusing_connector() -> Connector {
    Arc::new(|_owner, _intent| Box::pin(async { Err(RemoteConnectError::Cancelled) }))
}
struct GrantingDeploymentConsent;
impl DaemonDeploymentConsent for GrantingDeploymentConsent {
    fn authorize(
        &self,
        _: &shared_types::remote_consent::RemoteDeploymentConsentRequest,
    ) -> std::result::Result<(), RemoteConnectError> {
        Ok(())
    }
}
fn unpackaged_transport_config() -> RemoteTransportConfig {
    RemoteTransportConfig {
        known_hosts: PathBuf::from("/nonexistent/gitvane/remote_known_hosts"),
        artifacts: Vec::new(),
        client_version: ProtocolText::try_from("0.1.0".to_owned()).unwrap(),
        limits: TransportLimits::default(),
        consent: Arc::new(GrantingDeploymentConsent),
    }
}
async fn read(service: &RemoteConnectionService, window: &RegisteredRemoteWindow, endpoint: &str) {
    let result = service
        .request(window, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .unwrap();
    let RpcResponse::Success(success) = result else {
        panic!("populated success required");
    };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("branch result required");
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].target_sha, "a".repeat(40));
}

#[tokio::test]
async fn retained_window_authority_publishes_real_catalog_and_rejects_reused_label_authority() {
    let registry = Arc::new(RemoteConnections::default());
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) =
        service_connector(Arc::clone(&registry), 2, entered, Arc::clone(&release), 0).await;
    assert_eq!(fixtures.len(), 2);
    let service = RemoteConnectionService::with_connector(Handle::current(), registry, connector);
    let first = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    assert!(service.insert(service.scope("main".into(), service_window())).await.is_err());
    release.notify_one();
    let catalog = service.connect(&first, intent()).await.unwrap();
    assert_eq!(catalog.repositories().len(), 1);
    let old_endpoint = catalog.repositories()[0].endpoint();
    read(&service, &first, old_endpoint).await;
    service.destroyed(Arc::clone(&first.0));
    let second = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    assert!(!Arc::ptr_eq(&first.0.owner.identity, &second.0.owner.identity));
    release.notify_one();
    let catalog = service.connect(&second, intent()).await.unwrap();
    assert_eq!(catalog.repositories().len(), 1);
    let endpoint = catalog.repositories()[0].endpoint();
    assert!(service
        .request(&first, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .is_err());
    assert!(service
        .request(&second, old_endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .is_err());
    service.close_window(&first).await.unwrap();
    read(&service, &second, endpoint).await;
    service.shutdown().await.unwrap();
    assert!(service
        .request(&second, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .is_err());
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn cancelled_pending_attempt_stays_owned_until_window_close_joins_real_resources() {
    let registry = Arc::new(RemoteConnections::default());
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) =
        service_connector(Arc::clone(&registry), 1, Arc::clone(&entered), Arc::clone(&release), 0)
            .await;
    assert_eq!(fixtures.len(), 1);
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        Arc::clone(&registry),
        connector,
    );
    let window = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let task = tokio::spawn({
        let service = service.clone();
        let window = window.clone();
        async move { service.connect(&window, intent()).await }
    });
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();
    assert_eq!(window.0.attempts.lock().unwrap().len(), 1);
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    let closing = tokio::spawn({
        let service = service.clone();
        let window = window.clone();
        async move { service.close_window(&window).await }
    });
    tokio::time::timeout(WAIT, window.0.stop.cancelled()).await.unwrap();
    assert!(tokio::time::timeout(STILL_PENDING, async {
        while !closing.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_err());
    release.notify_one();
    assert!(tokio::time::timeout(WAIT, closing).await.unwrap().unwrap().is_err());
    assert!(registry.state.lock().unwrap().sessions.is_empty());
    assert!(service.connect(&window, intent()).await.is_err());
    for fixture in fixtures {
        fixture.joined().await;
    }
    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancelled_close_observer_preserves_real_cleanup_failure_for_app_shutdown() {
    let registry = Arc::new(RemoteConnections::default());
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) = service_connector(
        Arc::clone(&registry),
        1,
        Arc::clone(&entered),
        Arc::clone(&release),
        125,
    )
    .await;
    assert_eq!(fixtures.len(), 1);
    let service = RemoteConnectionService::with_connector(Handle::current(), registry, connector);
    let window = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let attempt = tokio::spawn({
        let service = service.clone();
        let window = window.clone();
        async move { service.connect(&window, intent()).await }
    });
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();
    attempt.abort();
    assert!(attempt.await.err().unwrap().is_cancelled());
    let mut cancellations = 0;
    for _ in 0..2 {
        let (started, observed) = oneshot::channel();
        let closing = tokio::spawn({
            let service = service.clone();
            let window = window.clone();
            async move {
                started.send(()).unwrap();
                service.close_window(&window).await
            }
        });
        tokio::time::timeout(WAIT, observed).await.unwrap().unwrap();
        tokio::time::timeout(WAIT, window.0.stop.cancelled()).await.unwrap();
        assert!(tokio::time::timeout(STILL_PENDING, async {
            while !closing.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_err());
        closing.abort();
        assert!(closing.await.err().unwrap().is_cancelled());
        cancellations += 1;
    }
    assert_eq!(cancellations, 2);
    release.notify_one();
    let error = tokio::time::timeout(WAIT, service.shutdown()).await.unwrap().unwrap_err();
    fn has_exit(error: &RemoteConnectError) -> bool {
        match error {
            RemoteConnectError::Exited { code: Some(125), .. } => true,
            RemoteConnectError::CleanupFailed { primary, cleanup } => {
                has_exit(primary) || has_exit(cleanup)
            }
            _ => false,
        }
    }
    assert!(has_exit(&error), "{error:?}");
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn unpackaged_daemon_artifacts_refuse_connect_before_any_ssh_work() {
    let config = unpackaged_transport_config();
    assert!(config.artifacts.is_empty());
    assert!(config.resolve().is_err());
    let service = RemoteConnectionService::new(
        Handle::current(),
        Arc::new(RemoteConnections::default()),
        config,
    );
    let window = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let error = service.connect(&window, intent()).await.unwrap_err();
    assert!(
        matches!(
            &error,
            RemoteConnectError::Protocol(shared_errors::Error::RemoteDaemonArtifactUnavailable)
        ),
        "{error:?}"
    );
    let mapped = crate::remote_connections::ipc_error(error);
    assert_eq!(mapped.code, crate::error::IpcErrorCode::RemoteDaemonArtifactUnavailable);
    assert!(mapped.remote_connect.is_some());
    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn release_window_drops_the_registered_label_and_tolerates_an_absent_one() {
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        Arc::new(RemoteConnections::default()),
        refusing_connector(),
    );
    let first = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let second = service.insert(service.scope("side".into(), service_window())).await.unwrap();
    assert!(!Arc::ptr_eq(&first.0, &second.0));
    assert_eq!(service.0.windows.lock().unwrap().len(), 2);
    service.release_window("absent").await.unwrap();
    assert_eq!(service.0.windows.lock().unwrap().len(), 2);
    service.release_window("main").await.unwrap();
    let labels: Vec<String> =
        service.0.windows.lock().unwrap().iter().map(|scope| scope.label.clone()).collect();
    assert_eq!(labels, vec!["side".to_owned()]);
    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn close_registered_window_keeps_the_label_on_failure_and_removes_it_on_success() {
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        Arc::new(RemoteConnections::default()),
        refusing_connector(),
    );
    let foreign = RemoteConnectionService::with_connector(
        Handle::current(),
        Arc::new(RemoteConnections::default()),
        refusing_connector(),
    );
    let registry = crate::remote_connections::RemoteWindowRegistry::default();
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    registry.insert("main".to_owned(), registered).unwrap();
    assert!(registry.get("main").is_ok());
    assert!(crate::remote_connections::close_registered_window(&foreign, &registry, "main")
        .await
        .is_err());
    assert!(registry.get("main").is_ok());
    crate::remote_connections::close_registered_window(&service, &registry, "main").await.unwrap();
    assert!(registry.get("main").is_err());
    assert!(service.0.windows.lock().unwrap().is_empty());
    service.shutdown().await.unwrap();
    foreign.shutdown().await.unwrap();
}
