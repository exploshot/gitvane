#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::remote_connections::{ConsentedTransportInputs, consented_transport};
use gitvane_core::remote_consent::{ConsentEnvironment, DeploymentConsentService};
use gitvane_core::remote_reopen::{
    CloneProgressReceiver, MAX_REMOTE_SESSIONS, RemoteSession, RemoteSessionConnector,
    RequestFuture, SessionFuture, SessionRemoteReopener, consent_target_for_recent,
};
use gitvane_core::remote_routing::{is_outcome_unknown, mutation_request, read_request};
use gitvane_core::remote_workers::{RemoteWorkerOrigin, RemoteWorkerSubscription, SendOutput};
use providers_remote::{
    Cancellation, DaemonDeploymentConsent, VerifiedDaemonArtifact, verify_daemon_artifact_bundle,
};
use shared_errors::{Error, ErrorClass, RemoteConnectError, RemoteConnectPhase};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::{
    RemoteDeploymentConsentRequest, RemoteDeploymentTarget, ResourceBundleStatus,
};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcResponse,
    RpcSuccess, RpcTypedFailure,
};
use shared_types::{CommitRequest, DiffTarget, Signature};
use store::DurableGrantee;
use workspace_runtime::dashboard::RetryPolicy;
use workspace_runtime::dashboard_reopen::{
    ConsentRequirement, RemoteReopen, RemoteReopener, ReopenOutcome,
};
use workspace_runtime::jobs::JobLane;

use workspace_runtime::mutations::MutationOperation;

use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::recent_repositories::{
    RemoteRecentLocation, RemoteRecentTarget, remote_recent_target,
};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const HOST: &str = "consent.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const RECENT: &str = "remote://consent.example.test:2222/srv/repo.git?user=operator";
const OTHER_RECENT: &str = "remote://other.example.test:2222/srv/other.git?user=operator";
const LOCAL_RECENT: &str = "/srv/local/repo";
const STAGED_CHILD: &str = "GITVANE_REMOTE_REOPEN_STAGED_CHILD";
const SSH_CALLS: &str = "ssh-calls";
const STAGING_MARKER: &str = ".gitvane-stage-";
const SESSION_ID: &str = "fixture-session-0001";
const INCARNATION_ID: &str = "fixture-incarnation-0001";
const GRANT_ID: &str = "fixture-grant-0001";
const CHANGE_TOKEN: &str = "fixture-change-token";
const REMOTE_MESSAGE: &str = "remote repository refused the probe";
const REFUSED_CODE: &str = "repository_uri_invalid";
const FIRST_BODY: &str = "first daemon build";
const SECOND_BODY: &str = "second daemon build";

#[derive(Clone, Copy)]
enum Probe {
    Attach,
    ChangeToken,
    Refused,
    PeerClosed,
    OutcomeUnknownOnTransport,
    TransportSucceeds,
    TransportPending,
}

type Gate = Box<dyn Fn(usize) -> Result<(), RemoteConnectError> + Send + Sync>;

const DAEMON_REPORT: &str = "daemon running: false, exit code: Some(1), stderr: boom";

struct FakeSession {
    endpoints: Mutex<Vec<String>>,
    probe: Probe,
    probes: Arc<AtomicUsize>,
    shutdowns: Arc<AtomicUsize>,
    failing_shutdown: bool,
    closed_peer_report: Option<&'static str>,
    index: usize,
    ended_below: Arc<AtomicUsize>,
}

fn session_endpoint(index: usize) -> String {
    format!("remote://20-fixture-session-{index:04}-{INCARNATION_ID}/{GRANT_ID}")
}

fn success(result: RepositoryResult) -> RpcResponse<RepositoryResult> {
    RpcResponse::Success(RpcSuccess {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        result,
    })
}

fn refusal() -> RpcResponse<RepositoryResult> {
    RpcResponse::Failure(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from(SESSION_ID.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from(INCARNATION_ID.to_owned()).unwrap(),
        id: RequestId::new(1).unwrap(),
        grant_id: RemoteGrantId::try_from(GRANT_ID.to_owned()).unwrap(),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from(REMOTE_MESSAGE.to_owned()).unwrap(),
            data: None,
            git_exit: None,
            typed: Some(Box::new(
                RpcTypedFailure::new(REFUSED_CODE, ErrorClass::InvalidInput).unwrap(),
            )),
        },
    })
}

fn outcome_unknown() -> RpcResponse<RepositoryResult> {
    let RpcResponse::Failure(mut failure) = refusal() else { unreachable!("refusal is a failure") };
    failure.error.code = RpcFailureCode::OutcomeUnknown;
    failure.error.typed = None;
    RpcResponse::Failure(failure)
}

const DAEMON_VERSION: &str = "test-daemon";

impl RemoteSession for FakeSession {
    fn endpoints(&self) -> Result<Vec<String>, Error> {
        Ok(self.endpoints.lock().unwrap().clone())
    }

    fn add_repository(&self, _label: ProtocolText, _path: String) -> SessionFuture<'_, String> {
        Box::pin(async move {
            if !matches!(self.probe, Probe::Attach) {
                return Err(RemoteConnectError::InvalidCatalog);
            }
            let mut endpoints = self.endpoints.lock().unwrap();
            let endpoint = format!("{}-attached-{}", endpoints[0], endpoints.len());
            endpoints.push(endpoint.clone());
            Ok(endpoint)
        })
    }

    fn daemon_version(&self) -> String {
        DAEMON_VERSION.to_owned()
    }

    fn request_cancellable(
        &self,
        endpoint: String,
        operation: RepositoryOperation,
        cancellation: Cancellation,
    ) -> RequestFuture<'_> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        let probe = self.probe;
        Box::pin(async move {
            assert!(self.endpoints.lock().unwrap().contains(&endpoint));
            assert!(matches!(
                operation,
                RepositoryOperation::Read(_) | RepositoryOperation::Transport(_)
            ));
            match probe {
                Probe::OutcomeUnknownOnTransport
                    if matches!(operation, RepositoryOperation::Transport(_)) =>
                {
                    Ok(outcome_unknown())
                }
                Probe::OutcomeUnknownOnTransport => Ok(success(RepositoryResult::Read(
                    ReadResult::ChangeToken(CHANGE_TOKEN.to_owned()),
                ))),
                Probe::TransportSucceeds => Ok(success(RepositoryResult::Transport(
                    TransportResult::Fetch(shared_types::FetchOutcome {
                        remote_name: "origin".to_owned(),
                        updates: Vec::new(),
                    }),
                ))),
                Probe::TransportPending
                    if matches!(operation, RepositoryOperation::Transport(_)) =>
                {
                    cancellation.cancelled().await;
                    Ok(success(RepositoryResult::Transport(TransportResult::Pull(daemon_pull()))))
                }
                Probe::Attach | Probe::ChangeToken | Probe::TransportPending => Ok(success(
                    RepositoryResult::Read(ReadResult::ChangeToken(CHANGE_TOKEN.to_owned())),
                )),
                Probe::Refused => Ok(refusal()),
                Probe::PeerClosed => Err(Error::RemotePeerClosed),
            }
        })
    }

    fn shutdown(&self) -> SessionFuture<'_, ()> {
        self.shutdowns.fetch_add(1, Ordering::SeqCst);
        let failing = self.failing_shutdown;
        Box::pin(async move {
            if failing { Err(RemoteConnectError::SupervisorStopped) } else { Ok(()) }
        })
    }

    fn ended(&self) -> bool {
        self.index < self.ended_below.load(Ordering::SeqCst)
    }

    fn closed_peer_report(&self) -> SessionFuture<'_, Option<String>> {
        let report = self.closed_peer_report.map(str::to_owned);
        Box::pin(async move { Ok(report) })
    }

    fn worker_origin(&self, _endpoint: &str) -> Result<RemoteWorkerOrigin, Error> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn resource_bundle_status(&self) -> ResourceBundleStatus {
        ResourceBundleStatus::Unknown
    }

    fn subscribe_worker_output(
        &self,
        _send: SendOutput,
    ) -> Result<RemoteWorkerSubscription, Error> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn acknowledge_worker_output(&self, _subscription: u64, _delivered: u64) -> Result<(), Error> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn release_worker_output(&self, _subscription: u64) -> Result<(), Error> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn worker_output_ended(&self) -> Result<Option<String>, Error> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn subscribe_clone_progress(&self) -> Result<CloneProgressReceiver, Error> {
        Err(Error::RemoteSessionUnavailable)
    }
}

struct FakeConnector {
    gate: Gate,
    probe: Probe,
    catalog_size: fn(usize) -> usize,
    rendezvous: Option<Arc<tokio::sync::Barrier>>,
    failing_shutdown: bool,
    closed_peer_report: Option<&'static str>,
    connects: AtomicUsize,
    probes: Arc<AtomicUsize>,
    shutdowns: Arc<AtomicUsize>,
    ended_below: Arc<AtomicUsize>,
    intents: Mutex<Vec<RemoteConnectIntent>>,
}

fn open_attempt() -> Result<(), RemoteConnectError> {
    Ok(())
}

fn unreachable_attempt() -> Result<(), RemoteConnectError> {
    Err(RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability })
}

impl FakeConnector {
    fn build(gate: Gate, probe: Probe) -> Self {
        Self {
            gate,
            probe,
            catalog_size: |_| 1,
            rendezvous: None,
            failing_shutdown: false,
            closed_peer_report: Some(DAEMON_REPORT),
            connects: AtomicUsize::new(0),
            probes: Arc::new(AtomicUsize::new(0)),
            shutdowns: Arc::new(AtomicUsize::new(0)),
            ended_below: Arc::new(AtomicUsize::new(0)),
            intents: Mutex::new(Vec::new()),
        }
    }

    fn new(gate: Gate, probe: Probe) -> Arc<Self> {
        Arc::new(Self::build(gate, probe))
    }

    fn open(probe: Probe) -> Arc<Self> {
        Self::new(Box::new(|_| open_attempt()), probe)
    }

    fn empty_catalog_after_first() -> Arc<Self> {
        Arc::new(Self {
            catalog_size: |attempt| usize::from(attempt == 0),
            ..Self::build(Box::new(|_| open_attempt()), Probe::ChangeToken)
        })
    }

    fn failing_shutdown(probe: Probe, rendezvous: Option<Arc<tokio::sync::Barrier>>) -> Arc<Self> {
        Arc::new(Self {
            rendezvous,
            failing_shutdown: true,
            closed_peer_report: None,
            ..Self::build(Box::new(|_| open_attempt()), probe)
        })
    }

    fn consented(
        service: Arc<DeploymentConsentService>,
        request: RemoteDeploymentConsentRequest,
        first_attempt: fn() -> Result<(), RemoteConnectError>,
    ) -> Arc<Self> {
        Self::new(
            Box::new(move |attempt| match attempt {
                0 => first_attempt(),
                _ => service.evaluate(&request),
            }),
            Probe::ChangeToken,
        )
    }

    fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }

    fn shutdowns(&self) -> usize {
        self.shutdowns.load(Ordering::SeqCst)
    }
}

impl RemoteSessionConnector for FakeConnector {
    fn connect(&self, intent: RemoteConnectIntent) -> SessionFuture<'_, Arc<dyn RemoteSession>> {
        let attempt = self.connects.fetch_add(1, Ordering::SeqCst);
        self.intents.lock().unwrap().push(intent);
        Box::pin(async move {
            if let Some(rendezvous) = &self.rendezvous {
                rendezvous.wait().await;
            }
            (self.gate)(attempt)?;
            let endpoints =
                (0..(self.catalog_size)(attempt)).map(|_| session_endpoint(attempt)).collect();
            Ok(Arc::new(FakeSession {
                endpoints: Mutex::new(endpoints),
                probe: self.probe,
                probes: Arc::clone(&self.probes),
                shutdowns: Arc::clone(&self.shutdowns),
                failing_shutdown: self.failing_shutdown,
                closed_peer_report: self.closed_peer_report,
                index: attempt,
                ended_below: Arc::clone(&self.ended_below),
            }) as Arc<dyn RemoteSession>)
        })
    }
}

fn reopen_over(connector: &Arc<FakeConnector>) -> (Arc<SessionRemoteReopener>, RemoteReopen) {
    let reopener = Arc::new(SessionRemoteReopener::new(
        Arc::clone(connector) as Arc<dyn RemoteSessionConnector>
    ));
    let reopen =
        RemoteReopen::new(Arc::clone(&reopener) as Arc<dyn RemoteReopener>, RetryPolicy::STANDARD);
    (reopener, reopen)
}

fn unreachable_code() -> &'static str {
    unreachable_attempt().unwrap_err().typed_code_class().0
}

fn failure_code(outcome: &ReopenOutcome) -> &'static str {
    match outcome {
        ReopenOutcome::Failed(failure) => failure.code,
        other => panic!("expected a failed reopen, got {other:?}"),
    }
}

fn location_of(path: &str) -> RemoteRecentLocation {
    let RemoteRecentTarget::Reconnectable(recent) = remote_recent_target(path).unwrap() else {
        panic!("fixture recent must be reconnectable");
    };
    recent.location()
}

fn endpoints(indexes: &[usize]) -> HashSet<String> {
    indexes.iter().map(|index| session_endpoint(*index)).collect()
}

fn target() -> RemoteDeploymentTarget {
    RemoteDeploymentTarget::new(HOST.to_owned(), Some(USER.to_owned()), PORT).unwrap()
}

fn host_target() -> DaemonArtifactTarget {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => DaemonArtifactTarget::Aarch64AppleDarwin,
        (_, "aarch64") => DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        _ => DaemonArtifactTarget::X86_64UnknownLinuxMusl,
    }
}

fn artifact(root: &Path, name: &str, body: &str) -> Arc<VerifiedDaemonArtifact> {
    let directory = root.join(name);
    fs::create_dir(&directory).unwrap();
    let image = format!("#!/bin/sh\nexit 0\n{body}\n");
    fs::write(directory.join("gitvane-daemon"), &image).unwrap();
    let digest = openssl::sha::sha256(image.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "product": "gitvane-daemon",
        "binaryVersion": env!("CARGO_PKG_VERSION"),
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": host_target(),
        "byteLength": image.len(),
        "sha256": digest,
    });
    fs::write(directory.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    Arc::new(
        verify_daemon_artifact_bundle(&directory, host_target(), env!("CARGO_PKG_VERSION"))
            .unwrap(),
    )
}

struct ConsentFixture {
    _root: tempfile::TempDir,
    database: Arc<store::SqlStore>,
    first_artifact: Arc<VerifiedDaemonArtifact>,
    second_artifact: Arc<VerifiedDaemonArtifact>,
    ssh_binary: PathBuf,
    known_hosts: PathBuf,
}

impl ConsentFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let database = Arc::new(store::open_app_sql_store(root.path()).unwrap());
        let first_artifact = artifact(root.path(), "first", FIRST_BODY);
        let second_artifact = artifact(root.path(), "second", SECOND_BODY);
        assert_ne!(first_artifact.manifest().sha256(), second_artifact.manifest().sha256());
        let target = host_target();
        let (uid, runtime_root) =
            if cfg!(target_os = "macos") { (501, "/private/tmp") } else { (1000, "/tmp") };
        let ssh_binary = root.path().join("ssh");
        fs::write(
            &ssh_binary,
            format!(
                "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname %s\\nuser %s\\nport %s\\n' '{HOST}' '{USER}' '{PORT}'; exit 0; fi\nprintf '%s\\n' \"$*\" >> '{}'\nprintf 'GITVANE_HOST_V2\\n{}\\n{}\\n{uid}\\n/home/operator\\n{runtime_root}/gv-{uid}\\n'\n",
                root.path().join(SSH_CALLS).display(),
                target.os(),
                target.arch(),
            ),
        )
        .unwrap();
        fs::set_permissions(&ssh_binary, fs::Permissions::from_mode(0o700)).unwrap();
        let known_hosts = root.path().join("known_hosts");
        fs::write(&known_hosts, b"populated fixture host key\n").unwrap();
        Self { _root: root, database, first_artifact, second_artifact, ssh_binary, known_hosts }
    }

    fn service(&self, artifact: &Arc<VerifiedDaemonArtifact>) -> Arc<DeploymentConsentService> {
        Arc::new(DeploymentConsentService::new(
            Arc::clone(&self.database),
            vec![Arc::clone(artifact)],
            None,
            DurableGrantee::Gui,
        ))
    }

    fn environment(&self) -> ConsentEnvironment {
        ConsentEnvironment::new(self.ssh_binary.clone(), self.known_hosts.clone())
    }

    async fn prepare(&self, service: &DeploymentConsentService) -> RemoteDeploymentConsentRequest {
        service
            .prepare(consent_target_for_recent(RECENT).unwrap(), &self.environment())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn reachable_recent_reopens_once_and_reuses_the_session() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (reopener, reopen) = reopen_over(&connector);
    let expected = ReopenOutcome::Reopened { endpoint: session_endpoint(0) };
    assert_eq!(reopen.reopen(RECENT).await, expected);
    assert_eq!(reopen.reopen(RECENT).await, expected);
    assert_eq!(reopen.reopen(&session_endpoint(0)).await, expected);
    assert_eq!(connector.connects(), 1);
    assert_eq!(connector.probes.load(Ordering::SeqCst), 3);
    {
        let intents = connector.intents.lock().unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].host(), HOST);
        assert_eq!(intents[0].user(), Some(USER));
        assert_eq!(intents[0].port(), PORT);
    }
    let sessions = reopener.sessions().unwrap();
    assert_eq!(sessions.live_endpoints.len(), 1);
    assert!(sessions.live_endpoints.contains(&session_endpoint(0)));
    assert!(reopener.session(&session_endpoint(0)).unwrap().is_some());
    reopener.shutdown_all().await.unwrap();
    assert_eq!(connector.shutdowns(), 1);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
}

#[tokio::test]
async fn host_summary_reports_the_live_session_host() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(0) }
    );
    let summary = reopener.host_summary(&session_endpoint(0)).unwrap();
    assert_eq!(summary.daemon_version, DAEMON_VERSION);
    assert_eq!(summary.repositories, 1);
    assert_eq!(summary.specs_request.host(), HOST);
    assert_eq!(summary.specs_request.user(), Some(USER));
    assert_eq!(summary.specs_request.port(), PORT);
    assert!(matches!(
        reopener.host_summary(&session_endpoint(1)),
        Err(Error::RemoteSessionUnavailable)
    ));
}

#[tokio::test]
async fn cancelled_connect_is_abandoned_and_clears_unreachable() {
    let connector = FakeConnector::new(
        Box::new(|attempt| match attempt {
            0 => open_attempt(),
            1 => unreachable_attempt(),
            _ => Err(RemoteConnectError::Cancelled),
        }),
        Probe::ChangeToken,
    );
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(OTHER_RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(0) }
    );
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), unreachable_code());
    let populated = reopener.sessions().unwrap();
    assert_eq!(populated.live_endpoints, endpoints(&[0]));
    assert_eq!(populated.unreachable_locations, HashSet::from([location_of(RECENT)]));
    let outcome = reopen.reopen(RECENT).await;
    let ReopenOutcome::Abandoned(failure) = outcome else {
        panic!("expected an abandoned reopen, got {outcome:?}");
    };
    assert_eq!(failure.code, RemoteConnectError::Cancelled.typed_code_class().0);
    assert_eq!(connector.connects(), 3);
    let after = reopener.sessions().unwrap();
    assert_eq!(after.live_endpoints, populated.live_endpoints);
    assert!(after.unreachable_locations.is_empty());
}

#[tokio::test]
async fn unreachable_host_is_a_typed_failure_and_recovers_on_reconnect() {
    let connector = FakeConnector::new(
        Box::new(|attempt| match attempt {
            0 => Err(RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability }),
            _ => Ok(()),
        }),
        Probe::ChangeToken,
    );
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), unreachable_code());
    let sessions = reopener.sessions().unwrap();
    assert_eq!(sessions.unreachable_locations.len(), 1);
    assert!(sessions.unreachable_locations.contains(&location_of(RECENT)));
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(1) }
    );
    let recovered = reopener.sessions().unwrap();
    assert!(recovered.unreachable_locations.is_empty());
    assert_eq!(recovered.live_endpoints.len(), 1);
    assert_eq!(connector.connects(), 2);
}

#[tokio::test]
async fn local_and_expired_session_paths_fail_without_connecting() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (_reopener, reopen) = reopen_over(&connector);
    let invalid = Error::RepositoryUriInvalid { input: String::new(), reason: "" };
    assert_eq!(failure_code(&reopen.reopen(LOCAL_RECENT).await), invalid.code());
    assert_eq!(
        failure_code(&reopen.reopen(&session_endpoint(0)).await),
        Error::RemoteSessionUnavailable.code()
    );
    assert_eq!(connector.connects(), 0);
}

#[tokio::test]
async fn connecting_again_replaces_an_ended_session() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (reopener, _reopen) = reopen_over(&connector);
    assert_eq!(reopener.connect(RECENT.to_owned()).await.unwrap(), session_endpoint(0));
    connector.ended_below.store(1, Ordering::SeqCst);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
    assert_eq!(reopener.connect(RECENT.to_owned()).await.unwrap(), session_endpoint(1));
    assert_eq!(connector.connects(), 2);
    assert_eq!(connector.shutdowns(), 1);
    assert_eq!(reopener.sessions().unwrap().live_endpoints, endpoints(&[1]));
}

#[tokio::test]
async fn refused_probe_fails_with_the_remote_code() {
    let connector = FakeConnector::open(Probe::Refused);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), REFUSED_CODE);
    assert_eq!(connector.probes.load(Ordering::SeqCst), 1);
    assert_eq!(reopener.sessions().unwrap().live_endpoints.len(), 1);
}

#[tokio::test]
async fn closed_peer_evicts_shuts_down_and_marks_the_location_unreachable() {
    let connector = FakeConnector::open(Probe::PeerClosed);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(reopener.connect(RECENT.to_owned()).await.unwrap(), session_endpoint(0));
    let populated = reopener.sessions().unwrap();
    assert_eq!(populated.live_endpoints, endpoints(&[0]));
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), Error::RemotePeerClosed.code());
    assert_eq!(connector.connects(), 1);
    assert_eq!(connector.shutdowns(), 1);
    let closed = reopener.sessions().unwrap();
    assert!(closed.live_endpoints.is_empty());
    assert_eq!(closed.unreachable_locations, HashSet::from([location_of(RECENT)]));
    assert!(reopener.session(&session_endpoint(0)).unwrap().is_none());
}

#[tokio::test]
async fn closed_peer_failure_carries_the_daemon_exit_report_under_the_same_code() {
    let connector = FakeConnector::open(Probe::PeerClosed);
    let (reopener, _reopen) = reopen_over(&connector);
    let endpoint = reopener.connect(RECENT.to_owned()).await.unwrap();
    let error = reopener.open(endpoint).await.unwrap_err();
    assert_eq!(error.code(), Error::RemotePeerClosed.code());
    assert!(error.to_string().contains(DAEMON_REPORT), "{error}");
}

#[tokio::test]
async fn closed_peer_keeps_the_typed_primary_and_attaches_the_cleanup_failure() {
    let connector = FakeConnector::failing_shutdown(Probe::PeerClosed, None);
    let (reopener, _reopen) = reopen_over(&connector);
    let endpoint = reopener.connect(RECENT.to_owned()).await.unwrap();
    assert_eq!(reopener.sessions().unwrap().live_endpoints, endpoints(&[0]));
    let error = reopener.open(endpoint).await.unwrap_err();
    assert!(matches!(error.primary(), Some(Error::RemotePeerClosed)));
    assert!(matches!(error.cleanup(), Some(Error::RemoteCall { .. })));
    assert_eq!(error.code(), Error::RemotePeerClosed.code());
    assert_eq!(connector.shutdowns(), 1);
    let closed = reopener.sessions().unwrap();
    assert!(closed.live_endpoints.is_empty());
    assert_eq!(closed.unreachable_locations, HashSet::from([location_of(RECENT)]));
}

#[tokio::test]
async fn distinct_hosts_connect_concurrently() {
    let rendezvous = Arc::new(tokio::sync::Barrier::new(2));
    let connector = Arc::new(FakeConnector {
        rendezvous: Some(rendezvous),
        ..FakeConnector::build(Box::new(|_| open_attempt()), Probe::ChangeToken)
    });
    let (reopener, _reopen) = reopen_over(&connector);
    let (first, second) = tokio::join!(
        reopener.connect(RECENT.to_owned()),
        reopener.connect(OTHER_RECENT.to_owned())
    );
    assert_ne!(first.unwrap(), second.unwrap());
    assert_eq!(connector.connects(), 2);
    assert_eq!(connector.shutdowns(), 0);
    assert_eq!(reopener.sessions().unwrap().live_endpoints.len(), 2);
}

#[tokio::test]
async fn empty_catalog_fails_and_releases_the_session() {
    let connector = FakeConnector::empty_catalog_after_first();
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(OTHER_RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(0) }
    );
    let populated = reopener.sessions().unwrap().live_endpoints;
    assert_eq!(populated, endpoints(&[0]));
    assert_eq!(
        failure_code(&reopen.reopen(RECENT).await),
        RemoteConnectError::InvalidCatalog.typed_code_class().0
    );
    assert_eq!(connector.connects(), 2);
    assert_eq!(connector.shutdowns(), 1);
    assert_eq!(reopener.sessions().unwrap().live_endpoints, populated);
}

#[tokio::test]
async fn session_capacity_refuses_a_new_location() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (reopener, reopen) = reopen_over(&connector);
    let paths: Vec<String> = (0..=MAX_REMOTE_SESSIONS)
        .map(|index| format!("remote://host-{index}.example.test:{PORT}/srv/repo.git?user={USER}"))
        .collect();
    assert_eq!(paths.len(), MAX_REMOTE_SESSIONS + 1);
    for (index, path) in paths.iter().take(MAX_REMOTE_SESSIONS).enumerate() {
        assert_eq!(
            reopen.reopen(path).await,
            ReopenOutcome::Reopened { endpoint: session_endpoint(index) }
        );
    }
    let refused = reopen.reopen(&paths[MAX_REMOTE_SESSIONS]).await;
    assert_eq!(failure_code(&refused), Error::Validation { reason: String::new() }.code());
    assert_eq!(connector.connects(), MAX_REMOTE_SESSIONS);
    assert_eq!(reopener.sessions().unwrap().live_endpoints.len(), MAX_REMOTE_SESSIONS);
}

#[tokio::test]
async fn recent_maps_to_its_consent_target() {
    assert_eq!(consent_target_for_recent(RECENT).unwrap(), target());
    assert!(matches!(
        consent_target_for_recent(&session_endpoint(0)),
        Err(RemoteConnectError::Protocol(Error::RemoteSessionUnavailable))
    ));
    assert!(consent_target_for_recent(LOCAL_RECENT).is_err());
}

#[tokio::test]
async fn missing_consent_requires_consent_then_approval_reopens() {
    let fixture = ConsentFixture::new();
    let service = fixture.service(&fixture.first_artifact);
    let request = fixture.prepare(&service).await;
    let connector =
        FakeConnector::consented(Arc::clone(&service), request.clone(), unreachable_attempt);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), unreachable_code());
    let unreachable = reopener.sessions().unwrap().unreachable_locations;
    assert_eq!(unreachable, HashSet::from([location_of(RECENT)]));
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::Missing)
    );
    assert!(reopener.sessions().unwrap().unreachable_locations.is_empty());
    let grant = service.approve(request.clone()).await.unwrap();
    assert!(grant.authorizes(&request));
    assert_eq!(service.list().unwrap().grants.len(), 1);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(2) }
    );
    assert_eq!(connector.connects(), 3);
    assert_eq!(reopener.sessions().unwrap().live_endpoints, endpoints(&[2]));
}

#[tokio::test]
async fn changed_artifact_requires_fresh_approval() {
    let fixture = ConsentFixture::new();
    let first = fixture.service(&fixture.first_artifact);
    let approved = fixture.prepare(&first).await;
    first.approve(approved).await.unwrap();
    let second = fixture.service(&fixture.second_artifact);
    let changed = fixture.prepare(&second).await;
    let connector = FakeConnector::consented(Arc::clone(&second), changed, unreachable_attempt);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), unreachable_code());
    let unreachable = reopener.sessions().unwrap().unreachable_locations;
    assert_eq!(unreachable, HashSet::from([location_of(RECENT)]));
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::ArtifactUnapproved)
    );
    assert!(reopener.sessions().unwrap().unreachable_locations.is_empty());
    assert_eq!(second.list().unwrap().grants.len(), 1);
}

#[tokio::test]
async fn declined_consent_persists_nothing_and_keeps_requiring_consent() {
    let fixture = ConsentFixture::new();
    let other = fixture.service(&fixture.second_artifact);
    let other_request = fixture.prepare(&other).await;
    other.approve(other_request).await.unwrap();
    let service = fixture.service(&fixture.first_artifact);
    assert_eq!(service.list().unwrap().grants.len(), 1);
    assert!(service.revoke(&target()).unwrap());
    let request = fixture.prepare(&service).await;
    assert!(service.decline(&request).unwrap());
    assert!(!service.decline(&request).unwrap());
    assert!(matches!(service.approve(request.clone()).await, Err(Error::Validation { .. })));
    assert!(service.list().unwrap().grants.is_empty());
    let connector = FakeConnector::consented(Arc::clone(&service), request, open_attempt);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(OTHER_RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(0) }
    );
    let populated = reopener.sessions().unwrap().live_endpoints;
    assert_eq!(populated, endpoints(&[0]));
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::Missing)
    );
    assert_eq!(connector.connects(), 2);
    assert_eq!(reopener.sessions().unwrap().live_endpoints, populated);
}

#[tokio::test(flavor = "current_thread")]
async fn staged_connector_without_a_grant_refuses_before_staging() {
    if std::env::var_os(STAGED_CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "staged_connector_without_a_grant_refuses_before_staging",
                "--nocapture",
            ])
            .env(STAGED_CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }

    let fixture = ConsentFixture::new();
    let root = fixture.ssh_binary.parent().unwrap().to_path_buf();
    let search_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(root.clone()).chain(std::env::split_paths(&search_path)),
    )
    .unwrap();
    unsafe { std::env::set_var("PATH", path) };
    let transport = consented_transport(ConsentedTransportInputs {
        database: Arc::clone(&fixture.database),
        artifacts: vec![Arc::clone(&fixture.first_artifact)],
        rejected_artifacts: Vec::new(),
        artifact_search: Default::default(),
        resource_dir: None,
        grantee: DurableGrantee::Gui,
        known_hosts: Ok(fixture.known_hosts.clone()),
        client_version: ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned()).unwrap(),
    });
    let reopener = Arc::new(SessionRemoteReopener::staged(Arc::new(transport.config)));
    let reopen =
        RemoteReopen::new(Arc::clone(&reopener) as Arc<dyn RemoteReopener>, RetryPolicy::STANDARD);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::Missing)
    );
    let calls = fs::read_to_string(root.join(SSH_CALLS)).unwrap();
    let invocations: Vec<&str> = calls.lines().collect();
    assert!(!invocations.is_empty());
    let staged: Vec<&&str> =
        invocations.iter().filter(|line| line.contains(STAGING_MARKER)).collect();
    assert!(staged.is_empty(), "staging ran before consent: {staged:?}");
}

#[tokio::test]
async fn location_reports_the_live_session_location_and_misses_typed() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (reopener, reopen) = reopen_over(&connector);
    assert!(matches!(
        reopener.location(&session_endpoint(0)),
        Err(Error::RemoteSessionUnavailable)
    ));
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(0) }
    );
    let location = reopener.location(&session_endpoint(0)).unwrap();
    assert_eq!(location, location_of(RECENT));
    assert_eq!(location.host, HOST);
    assert!(matches!(
        reopener.location(&session_endpoint(1)),
        Err(Error::RemoteSessionUnavailable)
    ));
}

fn wire_valid_fetch() -> TransportOperation {
    TransportOperation::Fetch {
        request: shared_types::FetchRequest {
            remote_name: "origin".to_owned(),
            refspecs: vec!["+refs/heads/*:refs/remotes/origin/*".to_owned()],
            prune: false,
            download_tags: false,
        },
    }
}

fn daemon_pull() -> shared_types::PullOutcome {
    shared_types::PullOutcome {
        branch_name: None,
        remote_name: None,
        upstream_ref: None,
        previous_oid: None,
        target_oid: None,
        head_oid: None,
        status: shared_types::PullStatus::Merged,
        refusal_reason: None,
        rebase: None,
    }
}

fn pull_job() -> shared_types::JobId {
    shared_types::JobId { query_key: "pull".to_owned(), sequence: 1 }
}

fn pull_operation() -> TransportOperation {
    TransportOperation::Pull {
        request: shared_types::PullRequest { policy: shared_types::PullPolicy::FastForwardOnly },
    }
}

#[tokio::test]
async fn remote_fetch_with_refspecs_settles_ok() {
    let connector = FakeConnector::open(Probe::TransportSucceeds);
    let (_reopener, reopen) = reopen_over(&connector);
    let endpoint = session_endpoint(0);
    assert_eq!(reopen.reopen(RECENT).await, ReopenOutcome::Reopened { endpoint: endpoint.clone() });
    let result = reopen.transport(endpoint, wire_valid_fetch(), None).await.unwrap();
    assert!(matches!(result, TransportResult::Fetch(_)));
}

#[tokio::test]
async fn remote_transport_surfaces_an_unknown_outcome() {
    let connector = FakeConnector::open(Probe::OutcomeUnknownOnTransport);
    let (_reopener, reopen) = reopen_over(&connector);
    let endpoint = session_endpoint(0);
    assert_eq!(reopen.reopen(RECENT).await, ReopenOutcome::Reopened { endpoint: endpoint.clone() });
    let unknown = reopen.transport(endpoint, wire_valid_fetch(), None).await.unwrap_err();
    assert!(is_outcome_unknown(&unknown));
}

#[tokio::test]
async fn remote_fetch_with_a_job_is_refused() {
    let connector = FakeConnector::open(Probe::TransportSucceeds);
    let (_reopener, reopen) = reopen_over(&connector);
    let endpoint = session_endpoint(0);
    assert_eq!(reopen.reopen(RECENT).await, ReopenOutcome::Reopened { endpoint: endpoint.clone() });
    let refused = reopen.transport(endpoint, wire_valid_fetch(), Some(pull_job())).await;
    assert!(matches!(refused, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn cancelling_a_remote_pull_surfaces_the_daemon_outcome() {
    let connector = FakeConnector::open(Probe::TransportPending);
    let (_reopener, reopen) = reopen_over(&connector);
    let endpoint = session_endpoint(0);
    assert_eq!(reopen.reopen(RECENT).await, ReopenOutcome::Reopened { endpoint: endpoint.clone() });
    let pull = reopen.transport(endpoint, pull_operation(), Some(pull_job()));
    let cancel = async {
        while !reopen.cancel_transport(&pull_job()).unwrap() {
            tokio::task::yield_now().await;
        }
    };
    let (result, ()) = tokio::join!(pull, cancel);
    assert!(
        matches!(result.unwrap(), TransportResult::Pull(outcome) if outcome.status == daemon_pull().status)
    );
}

#[tokio::test]
async fn same_host_attachment_reuses_the_session_and_shuts_it_down_once() {
    let connector = FakeConnector::open(Probe::Attach);
    let (reopener, _) = reopen_over(&connector);
    let first = reopener.connect(RECENT.to_owned()).await.unwrap();
    let recent = RECENT.replace("/srv/repo.git", "/srv/another.git");
    let second = reopener.connect(recent.clone()).await.unwrap();
    assert_ne!(first, second);
    assert_eq!(reopener.connect(recent).await.unwrap(), second);
    assert_eq!(connector.connects(), 1);
    assert_eq!(reopener.sessions().unwrap().live_endpoints.len(), 2);
    assert!(Arc::ptr_eq(
        &reopener.session(&first).unwrap().unwrap(),
        &reopener.session(&second).unwrap().unwrap()
    ));
    reopener.shutdown_all().await.unwrap();
    assert_eq!(connector.shutdowns(), 1);
}

#[test]

fn remote_working_tree_stage_commit_and_diff_stats_are_sent_to_the_daemon() {
    let author = Signature {
        name: "Ann".to_owned(),
        email: "ann@example.test".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    let request = CommitRequest {
        message: "change".to_owned(),
        author,
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let mutations = [
        MutationOperation::StageFile { path: "a.txt".to_owned() },
        MutationOperation::UnstageFile { path: "a.txt".to_owned() },
        MutationOperation::CreateCommit { request },
    ];
    for operation in &mutations {
        let sent = mutation_request(operation).unwrap();
        assert!(matches!(sent, RepositoryOperation::Mutation(_)));
    }
    let stats = ReadOperation::DiffStats {
        target: DiffTarget::WorkdirToIndex,
        paths: Vec::new(),
        tracked_only: false,
    };
    let sent = read_request(&stats, JobLane::Interactive).unwrap();
    assert!(matches!(
        sent,
        RepositoryOperation::ReadInLane { operation: ReadOperation::DiffStats { .. }, .. }
    ));
}
