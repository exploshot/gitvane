#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::remote_consent::{ConsentEnvironment, DeploymentConsentService};
use gitvane_core::remote_reopen::{
    MAX_REMOTE_SESSIONS, RemoteSession, RemoteSessionConnector, RequestFuture, SessionFuture,
    SessionRemoteReopener, consent_target_for_recent,
};
use providers_remote::{
    DaemonDeploymentConsent, VerifiedDaemonArtifact, verify_daemon_artifact_bundle,
};
use shared_errors::{Error, ErrorClass, RemoteConnectError, RemoteConnectPhase};
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::{RemoteDeploymentConsentRequest, RemoteDeploymentTarget};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcResponse,
    RpcSuccess, RpcTypedFailure,
};
use store::DurableGrantee;
use workspace_runtime::dashboard::RetryPolicy;
use workspace_runtime::dashboard_reopen::{
    ConsentRequirement, RemoteReopen, RemoteReopener, ReopenOutcome,
};
use workspace_runtime::reads::ReadResult;
use workspace_runtime::recent_repositories::{RemoteRecentTarget, remote_recent_target};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const HOST: &str = "consent.example.test";
const USER: &str = "operator";
const PORT: u16 = 2222;
const RECENT: &str = "remote://consent.example.test:2222/srv/repo.git?user=operator";
const LOCAL_RECENT: &str = "/srv/local/repo";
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
    ChangeToken,
    Refused,
    PeerClosed,
}

type Gate = Box<dyn Fn(usize) -> Result<(), RemoteConnectError> + Send + Sync>;

struct FakeSession {
    endpoints: Vec<String>,
    probe: Probe,
    probes: Arc<AtomicUsize>,
    shutdowns: Arc<AtomicUsize>,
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

impl RemoteSession for FakeSession {
    fn endpoints(&self) -> Vec<String> {
        self.endpoints.clone()
    }

    fn request(&self, endpoint: String, operation: RepositoryOperation) -> RequestFuture<'_> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        let probe = self.probe;
        Box::pin(async move {
            assert!(self.endpoints.contains(&endpoint));
            assert!(matches!(operation, RepositoryOperation::Read(_)));
            match probe {
                Probe::ChangeToken => Ok(success(RepositoryResult::Read(ReadResult::ChangeToken(
                    CHANGE_TOKEN.to_owned(),
                )))),
                Probe::Refused => Ok(refusal()),
                Probe::PeerClosed => Err(Error::RemotePeerClosed),
            }
        })
    }

    fn shutdown(&self) -> SessionFuture<'_, ()> {
        self.shutdowns.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

struct FakeConnector {
    gate: Gate,
    probe: Probe,
    catalog_size: usize,
    connects: AtomicUsize,
    probes: Arc<AtomicUsize>,
    shutdowns: Arc<AtomicUsize>,
    intents: Mutex<Vec<RemoteConnectIntent>>,
}

impl FakeConnector {
    fn new(gate: Gate, probe: Probe) -> Arc<Self> {
        Arc::new(Self {
            gate,
            probe,
            catalog_size: 1,
            connects: AtomicUsize::new(0),
            probes: Arc::new(AtomicUsize::new(0)),
            shutdowns: Arc::new(AtomicUsize::new(0)),
            intents: Mutex::new(Vec::new()),
        })
    }

    fn open(probe: Probe) -> Arc<Self> {
        Self::new(Box::new(|_| Ok(())), probe)
    }

    fn empty_catalog() -> Arc<Self> {
        Arc::new(Self {
            gate: Box::new(|_| Ok(())),
            probe: Probe::ChangeToken,
            catalog_size: 0,
            connects: AtomicUsize::new(0),
            probes: Arc::new(AtomicUsize::new(0)),
            shutdowns: Arc::new(AtomicUsize::new(0)),
            intents: Mutex::new(Vec::new()),
        })
    }

    fn consented(
        service: Arc<DeploymentConsentService>,
        request: RemoteDeploymentConsentRequest,
    ) -> Arc<Self> {
        Self::new(Box::new(move |_| service.evaluate(&request)), Probe::ChangeToken)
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
            (self.gate)(attempt)?;
            let endpoints = (0..self.catalog_size).map(|_| session_endpoint(attempt)).collect();
            Ok(Arc::new(FakeSession {
                endpoints,
                probe: self.probe,
                probes: Arc::clone(&self.probes),
                shutdowns: Arc::clone(&self.shutdowns),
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

fn failure_code(outcome: &ReopenOutcome) -> &'static str {
    match outcome {
        ReopenOutcome::Failed(failure) => failure.code,
        other => panic!("expected a failed reopen, got {other:?}"),
    }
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
                "#!/bin/sh\nif [ \"$1\" = '-G' ]; then printf 'hostname %s\\nuser %s\\nport %s\\n' '{HOST}' '{USER}' '{PORT}'; exit 0; fi\nprintf 'GITVANE_HOST_V2\\n{}\\n{}\\n{uid}\\n/home/operator\\n{runtime_root}/gv-{uid}\\n'\n",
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
    let intents = connector.intents.lock().unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].host(), HOST);
    assert_eq!(intents[0].user(), Some(USER));
    assert_eq!(intents[0].port(), PORT);
    let sessions = reopener.sessions().unwrap();
    assert_eq!(sessions.live_endpoints.len(), 1);
    assert!(sessions.live_endpoints.contains(&session_endpoint(0)));
    assert!(sessions.unreachable_locations.is_empty());
    assert!(reopener.session(&session_endpoint(0)).unwrap().is_some());
    reopener.shutdown_all().await.unwrap();
    assert_eq!(connector.shutdowns(), 1);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
}

#[tokio::test]
async fn cancelled_connect_is_abandoned() {
    let connector =
        FakeConnector::new(Box::new(|_| Err(RemoteConnectError::Cancelled)), Probe::ChangeToken);
    let (reopener, reopen) = reopen_over(&connector);
    let outcome = reopen.reopen(RECENT).await;
    let ReopenOutcome::Abandoned(failure) = outcome else {
        panic!("expected an abandoned reopen, got {outcome:?}");
    };
    assert_eq!(failure.code, RemoteConnectError::Cancelled.typed_code_class().0);
    assert_eq!(connector.connects(), 1);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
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
    let unreachable = RemoteConnectError::HostUnreachable { phase: RemoteConnectPhase::Capability };
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), unreachable.typed_code_class().0);
    let RemoteRecentTarget::Reconnectable(recent) = remote_recent_target(RECENT).unwrap() else {
        panic!("fixture recent must be reconnectable");
    };
    let sessions = reopener.sessions().unwrap();
    assert_eq!(sessions.unreachable_locations.len(), 1);
    assert!(sessions.unreachable_locations.contains(&recent.location()));
    assert!(sessions.live_endpoints.is_empty());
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
async fn refused_probe_fails_with_the_remote_code() {
    let connector = FakeConnector::open(Probe::Refused);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), REFUSED_CODE);
    assert_eq!(connector.probes.load(Ordering::SeqCst), 1);
    assert_eq!(reopener.sessions().unwrap().live_endpoints.len(), 1);
}

#[tokio::test]
async fn closed_peer_evicts_and_shuts_down_the_session() {
    let connector = FakeConnector::open(Probe::PeerClosed);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(failure_code(&reopen.reopen(RECENT).await), Error::RemotePeerClosed.code());
    assert_eq!(connector.shutdowns(), 1);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
    assert!(reopener.session(&session_endpoint(0)).unwrap().is_none());
}

#[tokio::test]
async fn empty_catalog_fails_and_releases_the_session() {
    let connector = FakeConnector::empty_catalog();
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        failure_code(&reopen.reopen(RECENT).await),
        RemoteConnectError::InvalidCatalog.typed_code_class().0
    );
    assert_eq!(connector.connects(), 1);
    assert_eq!(connector.shutdowns(), 1);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
}

#[tokio::test]
async fn session_capacity_refuses_a_new_location() {
    let connector = FakeConnector::open(Probe::ChangeToken);
    let (reopener, reopen) = reopen_over(&connector);
    let paths: Vec<String> = (0..=MAX_REMOTE_SESSIONS)
        .map(|index| format!("remote://{HOST}:{PORT}/srv/repo-{index}.git?user={USER}"))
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
    let connector = FakeConnector::consented(Arc::clone(&service), request.clone());
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::Missing)
    );
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
    let grant = service.approve(request.clone()).await.unwrap();
    assert!(grant.authorizes(&request));
    assert_eq!(service.list().unwrap().grants.len(), 1);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::Reopened { endpoint: session_endpoint(1) }
    );
    assert_eq!(connector.connects(), 2);
}

#[tokio::test]
async fn changed_artifact_requires_fresh_approval() {
    let fixture = ConsentFixture::new();
    let first = fixture.service(&fixture.first_artifact);
    let approved = fixture.prepare(&first).await;
    first.approve(approved).await.unwrap();
    let second = fixture.service(&fixture.second_artifact);
    let changed = fixture.prepare(&second).await;
    let connector = FakeConnector::consented(Arc::clone(&second), changed);
    let (_reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::ArtifactUnapproved)
    );
    assert_eq!(second.list().unwrap().grants.len(), 1);
}

#[tokio::test]
async fn declined_consent_persists_nothing_and_keeps_requiring_consent() {
    let fixture = ConsentFixture::new();
    let service = fixture.service(&fixture.first_artifact);
    let request = fixture.prepare(&service).await;
    assert!(service.decline(&request).unwrap());
    assert!(!service.decline(&request).unwrap());
    assert!(matches!(service.approve(request.clone()).await, Err(Error::Validation { .. })));
    assert!(service.list().unwrap().grants.is_empty());
    let connector = FakeConnector::consented(Arc::clone(&service), request);
    let (reopener, reopen) = reopen_over(&connector);
    assert_eq!(
        reopen.reopen(RECENT).await,
        ReopenOutcome::ConsentRequired(ConsentRequirement::Missing)
    );
    assert_eq!(connector.connects(), 1);
    assert!(reopener.sessions().unwrap().live_endpoints.is_empty());
}
