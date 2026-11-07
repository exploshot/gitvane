use super::*;
use crate::remote_connections::tests::{
    isolated_arc_registry, service_connector, service_connector_with_destination, service_window,
    window,
};
use providers_remote::{DaemonDeploymentConsent, StagedFiles, TransportLimits};
use shared_types::remote_connect::decode_remote_connect_intent;
use shared_types::remote_protocol::{ProtocolText, RpcResponse};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::Notify;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const WAIT: Duration = Duration::from_secs(20);
const STILL_PENDING: Duration = Duration::from_millis(50);
const INITIAL_CONNECT_ATTEMPT: usize = 0;
const FIRST_RECONNECT_ATTEMPT: usize = INITIAL_CONNECT_ATTEMPT + 1;
const FIRST_QUEUE_VALUE: usize = 1;
const OVERFLOW_QUEUE_VALUE: usize = 99;
const NO_EXECUTE_PERMISSIONS: u32 = 0o000;
const OWNER_EXECUTE_ONLY: u32 = 0o100;
const FIXTURE_USER: &str = "fixture";
const UNREGISTERED_ENDPOINT: &str = "/unregistered";
const STAGING_HOST: &str = "fixture.example.test";
const STAGED_FILES: u32 = 1;
const TOTAL_FILES: u32 = 2;

type SharedEmit = Arc<dyn Fn(&str) -> ConnectResult<()> + Send + Sync>;

#[test]
fn ssh_discovery_skips_files_not_executable_by_the_current_process() {
    let temporary = tempfile::tempdir().unwrap();
    let inaccessible_directory = temporary.path().join("first");
    let executable_directory = temporary.path().join("second");
    std::fs::create_dir(&inaccessible_directory).unwrap();
    std::fs::create_dir(&executable_directory).unwrap();
    let inaccessible = inaccessible_directory.join("ssh");
    let executable = executable_directory.join("ssh");
    std::fs::write(&inaccessible, b"").unwrap();
    std::fs::write(&executable, b"").unwrap();
    std::fs::set_permissions(
        &inaccessible,
        std::fs::Permissions::from_mode(NO_EXECUTE_PERMISSIONS),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(OWNER_EXECUTE_ONLY))
        .unwrap();
    let search_path = std::env::join_paths([inaccessible_directory, executable_directory]).unwrap();

    let discovered =
        gitvane_core::remote_connections::discover_ssh_binary_in(&search_path).unwrap();

    assert_eq!(discovered, executable);
}

#[test]
fn ssh_discovery_propagates_unexpected_candidate_inspection_errors() {
    let first_candidate = PathBuf::from("first/ssh");
    let candidates: Vec<PathBuf> = vec![first_candidate.clone(), PathBuf::from("second/ssh")];

    let result = gitvane_core::remote_connections::discover_ssh_binary_from_candidates(
        candidates,
        |candidate: &Path| -> std::io::Result<bool> {
            if candidate == first_candidate {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "candidate metadata denied",
                ))
            } else {
                Ok(false)
            }
        },
    );

    assert!(matches!(
        result,
        Err(shared_errors::Error::Repo {
            operation: gitvane_core::remote_connections::SSH_CANDIDATE_INSPECTION_OPERATION,
            path: Some(path),
            ..
        }) if path == first_candidate
    ));
}

#[test]
fn ssh_executable_check_ignores_only_missing_or_inaccessible_candidates() {
    let missing = gitvane_core::remote_connections::executable_access_failure(
        std::io::Error::from_raw_os_error(libc::ENOENT),
    );
    let inaccessible = gitvane_core::remote_connections::executable_access_failure(
        std::io::Error::from_raw_os_error(libc::EACCES),
    );
    let inspection_failure = gitvane_core::remote_connections::executable_access_failure(
        std::io::Error::from_raw_os_error(libc::EIO),
    );

    assert!(matches!(missing, Ok(false)));
    assert!(matches!(inaccessible, Ok(false)));
    assert_eq!(inspection_failure.err().and_then(|error| error.raw_os_error()), Some(libc::EIO));
}

#[test]
fn reconnect_queue_caps_pending_events_and_releases_rejected_reservations() {
    let (queue, mut receiver) = ReconnectQueue::new();
    let first_key = ("session-0".to_owned(), "incarnation-0".to_owned());
    assert!(matches!(queue.reserve(&first_key), Reservation::Reserved));
    assert!(matches!(
        queue.push_reserved(first_key.clone(), FIRST_QUEUE_VALUE),
        QueuePush::Enqueued
    ));
    assert!(matches!(queue.reserve(&first_key), Reservation::Duplicate));
    let mut enqueued = 1;
    for index in 1..MAX_PENDING_RECONNECT_EVENTS {
        let key = (format!("session-{index}"), format!("incarnation-{index}"));
        assert!(matches!(queue.reserve(&key), Reservation::Reserved));
        assert!(matches!(queue.push_reserved(key, index), QueuePush::Enqueued));
        enqueued += 1;
    }
    assert_eq!(enqueued, MAX_PENDING_RECONNECT_EVENTS);
    let pending = super::recover(&queue.pending);
    assert!(pending.len() >= enqueued);
    assert_eq!(pending.len(), MAX_PENDING_RECONNECT_EVENTS);
    drop(pending);
    let overflow_key = ("overflow-session".to_owned(), "overflow-incarnation".to_owned());
    assert!(matches!(queue.reserve(&overflow_key), Reservation::Full));
    let pending = super::recover(&queue.pending);
    assert!(pending.len() >= enqueued);
    assert_eq!(pending.len(), MAX_PENDING_RECONNECT_EVENTS);
    drop(pending);
    let (received_key, first_value) = receiver.try_recv().unwrap();
    assert_eq!(received_key, first_key);
    assert_eq!(first_value, FIRST_QUEUE_VALUE);
    queue.release(&first_key);
    ReconnectQueue::promote_deferred_with(&queue.sender, &queue.deferred);
    assert!(matches!(queue.reserve(&overflow_key), Reservation::Reserved));
    assert!(matches!(
        queue.push_reserved(overflow_key.clone(), OVERFLOW_QUEUE_VALUE),
        QueuePush::Enqueued
    ));
    let mut received = 1;
    let mut overflow_received = false;
    while let Ok((key, value)) = receiver.try_recv() {
        received += 1;
        overflow_received |= value == OVERFLOW_QUEUE_VALUE;
        queue.release(&key);
        ReconnectQueue::promote_deferred_with(&queue.sender, &queue.deferred);
    }
    assert_eq!(received, enqueued + 1);
    assert!(overflow_received);
    let sender = Arc::downgrade(&queue.sender);
    drop(queue);
    assert!(sender.upgrade().is_none());
    assert!(matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)));
}

#[test]
fn reconnect_queue_emits_disconnect_when_reservation_cap_is_reached() {
    let (queue, _receiver) = ReconnectQueue::<()>::new();
    let mut reserved = 0;
    for index in 0..MAX_PENDING_RECONNECT_EVENTS {
        let key = (format!("session-{index}"), format!("incarnation-{index}"));
        if matches!(queue.reserve(&key), Reservation::Reserved) {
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
    assert!(!emitted.is_empty());
    assert_eq!(emitted, ["disconnect"]);

    let duplicate_key = ("session-0".to_owned(), "incarnation-0".to_owned());
    let duplicate = queue.reserve_or_emit(&duplicate_key, "duplicate", |event| {
        emitted.push(event);
        Ok(())
    });

    assert!(matches!(duplicate, Ok(None)));
    assert_eq!(emitted, ["disconnect"]);
}

#[test]
fn reconnect_queue_accepts_shared_emit_callback_for_overflow() {
    let (queue, _receiver) = ReconnectQueue::<()>::new();
    for index in 0..MAX_PENDING_RECONNECT_EVENTS {
        let key = (format!("session-{index}"), format!("incarnation-{index}"));
        assert!(matches!(queue.reserve(&key), Reservation::Reserved));
    }
    let emitted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&emitted);
    let emit: SharedEmit = Arc::new(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let overflow_key = ("overflow-session".to_owned(), "overflow-incarnation".to_owned());

    let reservation = queue.reserve_or_emit(&overflow_key, "disconnect", |event| emit(event));

    assert!(matches!(reservation, Ok(None)));
    assert_eq!(emitted.load(Ordering::SeqCst), 1);
}

async fn launcher_pid(root: &std::path::Path) -> String {
    tokio::time::timeout(WAIT, async {
        loop {
            match std::fs::read_to_string(root.join("launcher-pid")) {
                Ok(pid)
                    if pid.ends_with('\n')
                        && pid.trim().parse::<std::num::NonZeroU32>().is_ok() =>
                {
                    break pid;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("launcher pid could not be read: {error}"),
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}
fn intent() -> RemoteConnectIntent {
    decode_remote_connect_intent(br#"{"schemaVersion":1,"host":"fixture.example.test","port":22,"repository":{"label":"Remote fixture","path":"/fixture/repository"}}"#).unwrap()
}
fn refusing_connector() -> Connector {
    Arc::new(|_owner, _intent| Box::pin(async { Err(RemoteConnectError::Cancelled) }))
}
struct GrantingDeploymentConsent;
impl DaemonDeploymentConsent for GrantingDeploymentConsent {
    fn evaluate(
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
        rejected_artifacts: Vec::new(),
        resource_dir: None,
        client_version: ProtocolText::try_from("0.1.0".to_owned()).unwrap(),
        limits: TransportLimits::default(),
        consent: Arc::new(GrantingDeploymentConsent),
    }
}

#[tokio::test]
async fn connected_service_provisions_missing_resources_only_for_its_live_session() {
    let (_app_data, registry) = isolated_arc_registry();
    let destination = shared_types::remote_consent::RemoteDeploymentTarget::new(
        intent().host().to_owned(),
        Some(FIXTURE_USER.to_owned()),
        intent().port(),
    )
    .unwrap();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination).await;
    let service = RemoteConnectionService::with_connector_and_config(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let (_foreign_app_data, foreign_registry) = isolated_arc_registry();
    let foreign = RemoteConnectionService::with_connector(
        Handle::current(),
        foreign_registry,
        refusing_connector(),
    );
    let catalog = service.connect(&registered, intent()).await.unwrap();
    assert_eq!(catalog.repositories().len(), 1);
    let endpoint = catalog.repositories()[0].endpoint();
    assert!(matches!(
        foreign.provision_worker_resources(&registered, endpoint).await,
        Err(RemoteConnectError::Protocol(_))
    ));
    assert!(matches!(
        service.provision_worker_resources(&registered, UNREGISTERED_ENDPOINT).await,
        Err(RemoteConnectError::InvalidCatalog)
    ));
    assert_eq!(
        service.provision_worker_resources(&registered, endpoint).await.unwrap(),
        ResourceBundleStatus::Missing
    );
    {
        let jobs = registered.0.staging.lock().unwrap();
        assert_eq!(jobs.len(), 1);
        assert!(jobs.values().all(|job| !job.reusable()));
    }
    service.shutdown().await.unwrap();
    assert!(matches!(
        service.provision_worker_resources(&registered, endpoint).await,
        Err(RemoteConnectError::InvalidCatalog)
    ));
    foreign.shutdown().await.unwrap();
    fixture.joined().await;
}
fn staging_job_registrations(events: &crate::remote_connections::tests::Collected) -> Vec<u64> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "stagingJobRegistered")
        .map(|event| event["event"]["job"]["sequence"].as_u64().unwrap())
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn first_provision_reuses_the_pending_connect_job_and_only_the_retry_registers_a_new_job() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let service = RemoteConnectionService::with_connector_and_config(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
    );
    let (owner, events) = window();
    let registered = service.insert(service.scope("main".into(), owner)).await.unwrap();
    let catalog = service.connect(&registered, intent()).await.unwrap();
    let endpoint = catalog.repositories()[0].endpoint();
    let connect_job = staging_job(&catalog);
    let connect_sequence = u64::from(connect_job.sequence);
    assert!(staging_job_registrations(&events).is_empty());
    assert_eq!(
        service.provision_worker_resources(&registered, endpoint).await.unwrap(),
        ResourceBundleStatus::Missing
    );
    assert!(staging_job_registrations(&events).is_empty());
    assert_eq!(
        service.provision_worker_resources(&registered, endpoint).await.unwrap(),
        ResourceBundleStatus::Missing
    );
    assert_eq!(staging_job_registrations(&events), vec![connect_sequence + 1]);
    service.shutdown().await.unwrap();
    fixture.joined().await;
}

fn destination() -> shared_types::remote_consent::RemoteDeploymentTarget {
    shared_types::remote_consent::RemoteDeploymentTarget::new(
        intent().host().to_owned(),
        Some(FIXTURE_USER.to_owned()),
        intent().port(),
    )
    .unwrap()
}

#[tokio::test]
async fn connect_returns_before_staging_completes_and_a_run_waits_for_it() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let stager_started = Arc::clone(&started);
    let stager_release = Arc::clone(&release);
    let stager: Stager = Arc::new(move |_, _, _, _| {
        let started = Arc::clone(&stager_started);
        let release = Arc::clone(&stager_release);
        Box::pin(async move {
            started.notify_one();
            release.notified().await;
            Ok(ResourceBundleStatus::Available)
        })
    });
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();

    let catalog =
        tokio::time::timeout(WAIT, service.connect(&registered, intent())).await.unwrap().unwrap();
    tokio::time::timeout(WAIT, started.notified()).await.unwrap();
    {
        let jobs = registered.0.staging.lock().unwrap();
        assert_eq!(jobs.len(), 1);
        assert!(jobs.values().all(|job| job.staged().is_none() && job.reusable()));
    }

    let endpoint = catalog.repositories()[0].endpoint();
    let run = service.provision_worker_resources(&registered, endpoint);
    tokio::pin!(run);
    assert!(tokio::time::timeout(STILL_PENDING, &mut run).await.is_err());
    release.notify_one();
    let staged = tokio::time::timeout(WAIT, run).await.unwrap().unwrap();
    assert_eq!(staged, ResourceBundleStatus::Available);

    service.shutdown().await.unwrap();
    fixture.joined().await;
}

fn staging_job(catalog: &shared_types::remote_connect::RemoteConnectionCatalog) -> JobId {
    catalog.resource_staging_job().clone()
}

fn staging_phase(
    service: &RemoteConnectionService,
    window: &RegisteredRemoteWindow,
    job: &JobId,
) -> shared_types::JobPhase {
    service.0.registry.poll_job(Some(&window.0.owner), job).unwrap().unwrap().phase
}

async fn settled_staging_phase(
    service: &RemoteConnectionService,
    window: &RegisteredRemoteWindow,
    job: &JobId,
) -> shared_types::JobPhase {
    tokio::time::timeout(WAIT, async {
        loop {
            let phase = staging_phase(service, window, job);
            if !matches!(phase, shared_types::JobPhase::Running) {
                return phase;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn staging_is_a_background_job_visible_from_connect_to_completion() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let stager_started = Arc::clone(&started);
    let stager_release = Arc::clone(&release);
    let stager: Stager = Arc::new(move |_, _, _, _| {
        let started = Arc::clone(&stager_started);
        let release = Arc::clone(&stager_release);
        Box::pin(async move {
            started.notify_one();
            release.notified().await;
            Ok(ResourceBundleStatus::Available)
        })
    });
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();

    let catalog = service.connect(&registered, intent()).await.unwrap();
    let job = staging_job(&catalog);
    tokio::time::timeout(WAIT, started.notified()).await.unwrap();
    assert!(matches!(staging_phase(&service, &registered, &job), shared_types::JobPhase::Running));

    release.notify_one();
    assert!(matches!(
        settled_staging_phase(&service, &registered, &job).await,
        shared_types::JobPhase::Succeeded
    ));
    service.shutdown().await.unwrap();
    fixture.joined().await;
}

#[tokio::test]
async fn staging_progress_reaches_the_job_before_it_settles() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let reported = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let stager_reported = Arc::clone(&reported);
    let stager_release = Arc::clone(&release);
    let stager: Stager = Arc::new(move |_, _, _, observer| {
        let reported = Arc::clone(&stager_reported);
        let release = Arc::clone(&stager_release);
        Box::pin(async move {
            observer(StagedFiles { staged: STAGED_FILES, total: TOTAL_FILES });
            reported.notify_one();
            release.notified().await;
            Ok(ResourceBundleStatus::Available)
        })
    });
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();

    let catalog = service.connect(&registered, intent()).await.unwrap();
    tokio::time::timeout(WAIT, reported.notified()).await.unwrap();

    let job = staging_job(&catalog);
    let progress = service.0.registry.poll_job(Some(&registered.0.owner), &job).unwrap().unwrap();
    assert_eq!(progress.completed_units, STAGED_FILES);
    assert_eq!(progress.total_units, Some(TOTAL_FILES));
    assert!(matches!(progress.phase, shared_types::JobPhase::Running));
    release.notify_one();
    assert!(matches!(
        settled_staging_phase(&service, &registered, &job).await,
        shared_types::JobPhase::Succeeded
    ));
    service.shutdown().await.unwrap();
    fixture.joined().await;
}

#[tokio::test]
async fn staging_failure_with_no_awaiting_run_fails_the_job_and_not_the_connect() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let stager: Stager =
        Arc::new(|_, _, _, _| Box::pin(async { Err(RemoteConnectError::ConsentMissing) }));
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();

    let catalog = service.connect(&registered, intent()).await.unwrap();

    assert_eq!(catalog.repositories().len(), 1);
    let job = staging_job(&catalog);
    match settled_staging_phase(&service, &registered, &job).await {
        shared_types::JobPhase::Failed { detail, code } => {
            assert_eq!(
                detail,
                RemoteConnectError::ConsentMissing.staging_failure_detail(STAGING_HOST)
            );
            assert_eq!(code.as_deref(), Some("remoteConnect"));
        }
        other => panic!("unexpected phase {other:?}"),
    }
    service.shutdown().await.unwrap();
    fixture.joined().await;
}

#[tokio::test]
async fn a_bundle_that_cannot_be_staged_fails_the_job() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let stager: Stager =
        Arc::new(|_, _, _, _| Box::pin(async { Ok(ResourceBundleStatus::Missing) }));
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();

    let catalog = service.connect(&registered, intent()).await.unwrap();

    let job = staging_job(&catalog);
    assert!(matches!(
        settled_staging_phase(&service, &registered, &job).await,
        shared_types::JobPhase::Failed { .. }
    ));
    service.shutdown().await.unwrap();
    fixture.joined().await;
}

#[tokio::test]
async fn cancelling_the_staging_job_stops_the_stager_and_fails_the_waiting_run() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let started = Arc::new(Notify::new());
    let stager_started = Arc::clone(&started);
    let stager: Stager = Arc::new(move |_, _, _, _| {
        let started = Arc::clone(&stager_started);
        Box::pin(async move {
            started.notify_one();
            std::future::pending().await
        })
    });
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let catalog = service.connect(&registered, intent()).await.unwrap();
    tokio::time::timeout(WAIT, started.notified()).await.unwrap();
    let job = staging_job(&catalog);
    let endpoint = catalog.repositories()[0].endpoint();
    let run = service.provision_worker_resources(&registered, endpoint);
    tokio::pin!(run);
    assert!(tokio::time::timeout(STILL_PENDING, &mut run).await.is_err());

    service
        .0
        .registry
        .cancel_job(
            Some(&registered.0.owner),
            &shared_types::JobCancelRequest {
                job: job.clone(),
                reason: shared_types::JobCancellationReason::RequestedByUser,
            },
        )
        .unwrap();

    assert!(matches!(
        settled_staging_phase(&service, &registered, &job).await,
        shared_types::JobPhase::Cancelled { .. }
    ));
    let error = tokio::time::timeout(WAIT, run).await.unwrap().unwrap_err();
    assert!(matches!(
        error,
        RemoteConnectError::ResourceStagingFailed { ref source, .. }
            if matches!(**source, RemoteConnectError::Cancelled)
    ));
    service.shutdown().await.unwrap();
    fixture.joined().await;
}

#[tokio::test]
async fn staging_failure_fails_the_run_naming_host_and_phase() {
    let (_app_data, registry) = isolated_arc_registry();
    let (connector, fixture) =
        service_connector_with_destination(Arc::clone(&registry), destination()).await;
    let stager: Stager =
        Arc::new(|_, _, _, _| Box::pin(async { Err(RemoteConnectError::ConsentMissing) }));
    let service = RemoteConnectionService::with_stager(
        Handle::current(),
        registry,
        connector,
        Some(Arc::new(unpackaged_transport_config())),
        stager,
    );
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    let catalog = service.connect(&registered, intent()).await.unwrap();
    let endpoint = catalog.repositories()[0].endpoint();

    let error = service.provision_worker_resources(&registered, endpoint).await.unwrap_err();

    match &error {
        RemoteConnectError::ResourceStagingFailed { host, phase, source } => {
            assert_eq!(host, intent().host());
            assert_eq!(*phase, shared_errors::RemoteConnectPhase::Upload);
            assert!(matches!(**source, RemoteConnectError::ConsentMissing));
        }
        other => panic!("unexpected error {other:?}"),
    }
    assert!(error.to_string().contains(intent().host()));
    service.shutdown().await.unwrap();
    fixture.joined().await;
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

async fn wait_for_event(
    events: &crate::remote_connections::tests::Collected,
    kind: &str,
) -> serde_json::Value {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(event) =
                events.lock().unwrap().iter().find(|event| event["event"]["type"] == kind).cloned()
            {
                break event;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn dropped_cancelled_attempt_does_not_reject_the_next_connect() {
    let (_app_data, registry) = isolated_arc_registry();
    let fixture_entered = Arc::new(Notify::new());
    let fixture_release = Arc::new(Notify::new());
    let (fixture_connector, fixtures) =
        service_connector(Arc::clone(&registry), 1, fixture_entered, fixture_release.clone(), 0)
            .await;
    let cancelled_entered = Arc::new(Notify::new());
    let cancelled_release = Arc::new(Notify::new());
    let connector_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = Arc::clone(&connector_calls);
    let first_entered = Arc::clone(&cancelled_entered);
    let first_release = Arc::clone(&cancelled_release);
    let connector: Connector = Arc::new(move |owner, intent| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let entered = Arc::clone(&first_entered);
            let release = Arc::clone(&first_release);
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                Err(RemoteConnectError::Cancelled)
            })
        } else {
            fixture_connector(owner, intent)
        }
    });
    let service = RemoteConnectionService::with_connector(Handle::current(), registry, connector);
    let (owner, _) = window();
    let registered = service.insert(service.scope("cancelled".into(), owner)).await.unwrap();
    let cancelled_service = service.clone();
    let cancelled_window = registered.clone();
    let cancelled =
        tokio::spawn(async move { cancelled_service.connect(&cancelled_window, intent()).await });
    tokio::time::timeout(WAIT, cancelled_entered.notified()).await.unwrap();
    cancelled.abort();
    let _ = cancelled.await;
    cancelled_release.notify_one();
    tokio::time::timeout(WAIT, async {
        loop {
            let attempts = lock(&registered.0.attempts).unwrap().clone();
            let Some(attempt) = attempts.first() else {
                tokio::task::yield_now().await;
                continue;
            };
            if attempt.worker.lock().await.as_ref().is_some_and(JoinHandle::is_finished) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    fixture_release.notify_one();

    let connected = service.connect(&registered, intent()).await;

    assert!(connected.is_ok());
    service.shutdown().await.unwrap();
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn reconnect_propagates_retired_observation_errors_after_disconnect_event() {
    let (_app_data, registry) = isolated_arc_registry();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) =
        service_connector(Arc::clone(&registry), 1, entered, release.clone(), 0).await;
    let service = RemoteConnectionService::with_connector(Handle::current(), registry, connector);
    let (owner, events) = window();
    let registered = service.insert(service.scope("active".into(), owner)).await.unwrap();
    release.notify_one();
    let catalog = service.connect(&registered, intent()).await.unwrap();
    let event =
        catalog.disconnected(RemoteDisconnectReason::TransportLost, None).into_iter().next();
    let event = event.expect("catalog contains a repository disconnect event");

    let outcome = service.reconnect(Arc::clone(&registered.0), event, intent()).await;

    assert!(matches!(outcome, Err(RemoteConnectError::Protocol(_))));
    {
        let emitted = events.lock().unwrap();
        assert!(!emitted.is_empty());
        assert_eq!(emitted[0]["event"]["type"], "disconnected");
    }
    service.shutdown().await.unwrap();
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn spontaneous_published_daemon_exit_reconnects_with_fresh_route() {
    let (_app_data, registry) = isolated_arc_registry();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) =
        service_connector(Arc::clone(&registry), 2, Arc::clone(&entered), Arc::clone(&release), 0)
            .await;
    assert_eq!(fixtures.len(), 2);
    let service = RemoteConnectionService::with_connector(Handle::current(), registry, connector);
    let (owner, events) = window();
    let registered = service.insert(service.scope("main".into(), owner)).await.unwrap();
    release.notify_one();
    let first = service.connect(&registered, intent()).await.unwrap();
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();
    let old_endpoint = first.repositories()[0].endpoint().to_owned();
    read(&service, &registered, &old_endpoint).await;
    let pid = launcher_pid(fixtures[0].root.path()).await;
    let killed = std::process::Command::new("kill").args(["-TERM", pid.trim()]).status().unwrap();
    assert!(killed.success());
    let reconnecting = wait_for_event(&events, "reconnecting").await;
    assert_eq!(reconnecting["endpoint"].as_str(), Some(old_endpoint.as_str()));
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();
    release.notify_one();
    let reconnected = wait_for_event(&events, "reconnected").await;
    let new_endpoint =
        reconnected["event"]["catalog"]["repositories"][0]["endpoint"].as_str().unwrap();
    assert_ne!(new_endpoint, old_endpoint);
    assert!(
        service
            .request(
                &registered,
                &old_endpoint,
                RepositoryOperation::Read(ReadOperation::Branches {})
            )
            .await
            .is_err()
    );
    read(&service, &registered, new_endpoint).await;
    service.shutdown().await.unwrap();
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn failed_reconnects_discharge_retired_error_after_disconnected_event() {
    let (_app_data, registry) = isolated_arc_registry();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) =
        service_connector(Arc::clone(&registry), 1, Arc::clone(&entered), Arc::clone(&release), 0)
            .await;
    assert_eq!(fixtures.len(), 1);
    let initial_connector = connector.clone();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let connector_attempts = Arc::clone(&attempts);
    let retry_entered = Arc::new(Notify::new());
    let retry_release = Arc::new(Notify::new());
    let connector_retry_entered = Arc::clone(&retry_entered);
    let connector_retry_release = Arc::clone(&retry_release);
    let reconnect_connector: Connector = Arc::new(move |owner, intent| {
        let attempt = connector_attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == INITIAL_CONNECT_ATTEMPT {
            initial_connector(owner, intent)
        } else {
            let retry_entered = Arc::clone(&connector_retry_entered);
            let retry_release = Arc::clone(&connector_retry_release);
            Box::pin(async move {
                if attempt == FIRST_RECONNECT_ATTEMPT {
                    retry_entered.notify_one();
                    retry_release.notified().await;
                }
                Err(RemoteConnectError::Io {
                    phase: shared_errors::RemoteConnectPhase::Launch,
                    operation: "fixture_reconnect",
                    source: std::io::Error::other("fixture reconnect failed"),
                })
            })
        }
    });
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        Arc::clone(&registry),
        reconnect_connector,
    );
    let (owner, events) = window();
    let registered = service.insert(service.scope("main".into(), owner)).await.unwrap();
    release.notify_one();
    let catalog = service.connect(&registered, intent()).await.unwrap();
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();
    let pid = launcher_pid(fixtures[0].root.path()).await;
    let killed = std::process::Command::new("kill").args(["-TERM", pid.trim()]).status().unwrap();
    assert!(killed.success());
    wait_for_event(&events, "reconnecting").await;
    tokio::time::timeout(WAIT, retry_entered.notified()).await.unwrap();
    assert_eq!(lock(&registry.unreported).unwrap().len(), 1);
    retry_release.notify_one();
    let disconnected = wait_for_event(&events, "disconnected").await;
    assert_eq!(disconnected["event"]["type"], "disconnected");
    assert_eq!(attempts.load(Ordering::SeqCst), RECONNECT_ATTEMPTS + 1);
    tokio::time::timeout(WAIT, async {
        loop {
            if lock(&registry.unreported).unwrap().is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(lock(&registry.unreported).unwrap().len(), 0);
    assert_eq!(catalog.repositories().len(), 1);
    service.shutdown().await.unwrap();
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn non_retryable_reconnect_failure_is_returned_after_disconnection_is_published() {
    let (_app_data, registry) = isolated_arc_registry();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (initial_connector, fixtures) =
        service_connector(Arc::clone(&registry), 1, Arc::clone(&entered), Arc::clone(&release), 0)
            .await;
    assert_eq!(fixtures.len(), 1);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let connector_calls = Arc::clone(&calls);
    let connector: Connector = Arc::new(move |owner, intent| {
        if connector_calls.fetch_add(1, Ordering::SeqCst) == INITIAL_CONNECT_ATTEMPT {
            initial_connector(owner, intent)
        } else {
            Box::pin(async { Err(RemoteConnectError::Cancelled) })
        }
    });
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        Arc::clone(&registry),
        connector,
    );
    let (owner, events) = window();
    let scope = Arc::new(WindowScope {
        service: Arc::clone(&service.0.identity),
        label: "main".to_owned(),
        reconnect_emit: Arc::clone(&owner.emit),
        owner,
        stop: Cancellation::default(),
        attempts: Mutex::new(Vec::new()),
        intents: Arc::new(Mutex::new(HashMap::new())),
        staging: Mutex::new(HashMap::new()),
        closing: AtomicBool::new(false),
        observer: AsyncMutex::new(None),
    });
    let registered = RegisteredRemoteWindow(Arc::clone(&scope));
    release.notify_one();
    let catalog = service.connect(&registered, intent()).await.unwrap();
    tokio::time::timeout(WAIT, entered.notified()).await.unwrap();
    let pid = launcher_pid(fixtures[0].root.path()).await;
    let killed = std::process::Command::new("kill").args(["-TERM", pid.trim()]).status().unwrap();
    assert!(killed.success());
    wait_for_event(&events, "disconnected").await;
    let mut disconnected_events = catalog
        .disconnected(shared_types::remote_connect::RemoteDisconnectReason::TransportLost, None);
    assert_eq!(disconnected_events.len(), 1);
    let event = disconnected_events.remove(0);

    let result = service.reconnect(Arc::clone(&scope), event, intent()).await;

    assert!(matches!(result, Err(RemoteConnectError::Cancelled)));
    assert_eq!(calls.load(Ordering::SeqCst), FIRST_RECONNECT_ATTEMPT + 1);
    let disconnected = events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event["event"]["type"] == "disconnected")
        .count();
    assert_eq!(disconnected, 2);
    service.shutdown().await.unwrap();
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[test]
fn retry_requires_observed_launcher_exit_without_other_cleanup_failures() {
    let exit = RemoteConnectError::LauncherExited;
    assert!(observed_launcher_exit(&exit));
    let failed_exit = RemoteConnectError::CleanupFailed {
        primary: Box::new(exit),
        cleanup: Box::new(RemoteConnectError::Exited {
            phase: shared_errors::RemoteConnectPhase::Launch,
            code: Some(125),
        }),
    };
    assert!(observed_launcher_exit(&failed_exit));
    let incomplete = RemoteConnectError::CleanupFailed {
        primary: Box::new(failed_exit),
        cleanup: Box::new(RemoteConnectError::Timeout {
            phase: shared_errors::RemoteConnectPhase::Shutdown,
            budget: TIMEOUT_BUDGET,
        }),
    };
    assert!(!observed_launcher_exit(&incomplete));
}

#[tokio::test]
async fn retained_window_authority_publishes_real_catalog_and_rejects_reused_label_authority() {
    let (_app_data, registry) = isolated_arc_registry();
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
    assert!(
        service
            .request(&first, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
            .await
            .is_err()
    );
    assert!(
        service
            .request(&second, old_endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
            .await
            .is_err()
    );
    service.close_window(&first).await.unwrap();
    read(&service, &second, endpoint).await;
    service.shutdown().await.unwrap();
    assert!(
        service
            .request(&second, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
            .await
            .is_err()
    );
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn cancelled_pending_attempt_stays_owned_until_window_close_joins_real_resources() {
    let (_app_data, registry) = isolated_arc_registry();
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
    assert!(
        tokio::time::timeout(STILL_PENDING, async {
            while !closing.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_err()
    );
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
    let (_app_data, registry) = isolated_arc_registry();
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
        assert!(
            tokio::time::timeout(STILL_PENDING, async {
                while !closing.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_err()
        );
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
    let (_app_data, connections) = isolated_arc_registry();
    let service = RemoteConnectionService::new(Handle::current(), connections, config);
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
    let (_app_data, connections) = isolated_arc_registry();
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        connections,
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
async fn close_registered_window_removes_the_label_after_each_close_attempt() {
    let (_app_data, connections) = isolated_arc_registry();
    let (_foreign_app_data, foreign_connections) = isolated_arc_registry();
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        connections,
        refusing_connector(),
    );
    let foreign = RemoteConnectionService::with_connector(
        Handle::current(),
        foreign_connections,
        refusing_connector(),
    );
    let registry = crate::remote_connections::RemoteWindowRegistry::default();
    let registered = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    registry.insert("main".to_owned(), registered.clone()).unwrap();
    assert!(registry.get("main").is_ok());
    assert!(
        crate::remote_connections::close_registered_window(&foreign, &registry, "main")
            .await
            .is_err()
    );
    assert!(registry.get("main").is_err());
    registry.insert("main".to_owned(), registered).unwrap();
    assert_eq!(service.0.windows.lock().unwrap().len(), 1);
    crate::remote_connections::close_registered_window(&service, &registry, "main").await.unwrap();
    assert!(registry.get("main").is_err());
    assert!(service.0.windows.lock().unwrap().is_empty());
    service.shutdown().await.unwrap();
    foreign.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_cleanup_allows_the_same_window_label_to_register_again() {
    let (_app_data, connections) = isolated_arc_registry();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (connector, fixtures) = service_connector(
        Arc::clone(&connections),
        1,
        Arc::clone(&entered),
        Arc::clone(&release),
        125,
    )
    .await;
    assert_eq!(fixtures.len(), 1);
    let service =
        RemoteConnectionService::with_connector(Handle::current(), connections, connector);
    let registry = crate::remote_connections::RemoteWindowRegistry::default();
    let first = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    registry.insert("main".to_owned(), first.clone()).unwrap();
    release.notify_one();
    let catalog = service.connect(&first, intent()).await.unwrap();
    assert_eq!(catalog.repositories().len(), 1);
    assert_eq!(service.0.windows.lock().unwrap().len(), 1);
    let result =
        crate::remote_connections::close_registered_window(&service, &registry, "main").await;
    assert!(result.is_err());
    assert!(registry.get("main").is_err());
    assert_eq!(service.0.windows.lock().unwrap().len(), 0);
    let second = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    registry.insert("main".to_owned(), second).unwrap();
    crate::remote_connections::close_registered_window(&service, &registry, "main").await.unwrap();
    service.shutdown().await.unwrap();
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn reload_release_retires_only_the_previous_window_identity() {
    let (_app_data, connections) = isolated_arc_registry();
    let service = RemoteConnectionService::with_connector(
        Handle::current(),
        connections,
        refusing_connector(),
    );
    let registry = crate::remote_connections::RemoteWindowRegistry::default();
    let old = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    registry.insert("main".to_owned(), old.clone()).unwrap();
    assert!(registry.insert("main".to_owned(), old.clone()).is_err());
    let released = registry.take_for_release("main").unwrap().unwrap();
    assert!(released.0.stop.requested());
    let current = service.insert(service.scope("main".into(), service_window())).await.unwrap();
    registry.insert("main".to_owned(), current.clone()).unwrap();
    service.close_window(&released).await.unwrap();
    assert!(!current.0.stop.requested());
    assert!(registry.get("main").is_ok());
    service.shutdown().await.unwrap();
}

const DIAGNOSED_HOST: &str = "diagnosed.example";

fn diagnosed(error: RemoteConnectError) -> RemoteConnectError {
    error.diagnosed(shared_errors::RemoteConnectDiagnostics {
        host: DIAGNOSED_HOST.to_owned(),
        elapsed: Duration::ZERO,
        budget: None,
    })
}

async fn reap_worker_result(result: ConnectResult<()>) -> ConnectResult<()> {
    let attempt = Attempt { worker: AsyncMutex::new(Some(tokio::spawn(async move { result }))) };
    let reaped = attempt.reap().await;
    assert!(attempt.worker.lock().await.is_none());
    reaped
}

#[tokio::test]
async fn reaping_a_diagnosed_cancelled_worker_is_a_clean_cancellation() {
    assert!(reap_worker_result(Err(diagnosed(RemoteConnectError::Cancelled))).await.is_ok());
    assert!(reap_worker_result(Err(RemoteConnectError::Cancelled)).await.is_ok());
    assert!(reap_worker_result(Ok(())).await.is_ok());
}

#[tokio::test]
async fn reaping_a_diagnosed_non_cancellation_failure_is_reported() {
    let error =
        reap_worker_result(Err(diagnosed(RemoteConnectError::UnsupportedHost))).await.unwrap_err();
    assert!(matches!(error.without_diagnostics(), RemoteConnectError::UnsupportedHost));
}
