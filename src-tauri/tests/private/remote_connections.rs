use super::*;
use providers_remote::{
    AuthSecret, InvalidationReceiver, InvalidationSink, PendingInvalidation, ReadHandler,
    RemoteServer, SshDaemonLauncher, SshLauncherConfig, SshLauncherExit, SshTunnelConfig,
    TransportLimits, invalidation_channel,
};
use shared_errors::Result as BackendResult;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_clone::{CloneCredentialMode, CloneDepthMode, CloneDestination, CloneUrl};
use shared_types::remote_events::InvalidationKind;
use shared_types::remote_protocol::*;
use shared_types::{BranchRef, RefKind};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use tauri::Manager;
use workspace_runtime::clone_operation::{CloneOperation, CloneResult};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TIMEOUT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
const WAIT: Duration = Duration::from_secs(15);
const SHUTDOWN_RETRY_TEST_DEADLINE: Duration = Duration::from_millis(20);
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");
const FIXTURE_REPO_GRANT: &str = "fixture-grant-one";
const OUT_OF_SCOPE_GRANT: &str = "fixture-grant-other";
const OUT_OF_SCOPE_HOST: &str = "other.example.test";
const INSIGHTS_WINDOW: &str = "insights";
const INSIGHTS_REPOSITORY_PATH: &str = "/fixture/repository";
const INSIGHTS_INTENT: &[u8] = br#"{"schemaVersion":1,"host":"fixture.example.test","port":22,"repository":{"label":"Remote fixture","path":"/fixture/repository"}}"#;
const FIXTURE_HOST_GRANT: &str = "fixture-host-grant-one";
const FIXTURE_CLONE_JOB_ID: &str = "fixture-clone-job-000001";
const FIXTURE_CLONE_URL: &str = "https://127.0.0.1:1/repo.git";
const FIXTURE_CLONE_DESTINATION: &str = "/srv/gitvane/fixture-repo";
const FIXTURE_AUTH_BYTE: u8 = 9;
const FIXTURE_AUTH_HEX: &str = "09";
const FIXTURE_AUTH_LENGTH: usize = 32;
const FIXTURE_CLIENT_NONCE: &str = "fixture-client-nonce";
const FIXTURE_VERSION: &str = "fixture";
const FIRST_SEQUENCE: u64 = 1;
const FIXTURE_GIT_EXIT_CODE: u8 = 1;
const CLEAN_LAUNCHER_EXIT_CODE: u8 = 0;
const WIDE_GENERATION: u64 = 9_007_199_254_740_993;
const FIRST_INVALIDATION_SEQUENCE: &str = "1";
const TUNNEL_PENDING_SOCKET_BASENAME: &str = "p";
const PACKAGED_RESOURCE_DIRECTORY: &str = "/usr/lib/GitVane";
const MIN_CONNECT_ERROR_VARIANTS: usize = 32;
const STAGING_HOST: &str = "fixture.example.test";
pub(super) type Collected = Arc<Mutex<Vec<serde_json::Value>>>;

#[tokio::test]
async fn second_client_shutdown_attempt_expires_at_its_deadline() {
    let result = bounded_client_shutdown(
        || async { std::future::pending::<Result<(), Error>>().await },
        SHUTDOWN_RETRY_TEST_DEADLINE,
    )
    .await;
    assert!(matches!(
        result,
        Err(ConnectError::Timeout { phase: RemoteConnectPhase::Shutdown, .. })
    ));
}

pub(super) fn window() -> (RemoteWindow, Collected) {
    let collected = Arc::new(Mutex::new(Vec::new()));
    let output = collected.clone();
    (
        RemoteWindow {
            identity: Arc::new(()),
            closed: Arc::new(AtomicBool::new(false)),
            emit: Arc::new(move |event| {
                output.lock().unwrap().push(serde_json::to_value(event).unwrap());
                Ok(())
            }),
            emit_clone_progress: Arc::new(|_frame| Ok(())),
            outputs: Arc::default(),
        },
        collected,
    )
}

#[tokio::test]
async fn repository_pr_insights_command_admits_grant_before_unavailable_state() {
    let (directory, connections) = isolated_arc_registry();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let handler = ReadFixture::default();
    let (connector, fixtures) = service_connector_with(
        Arc::clone(&connections),
        vec![handler.clone()],
        Arc::clone(&entered),
        Arc::clone(&release),
        0,
    )
    .await;
    assert_eq!(fixtures.len(), 1);
    let service = super::service::RemoteConnectionService::with_connector(
        Handle::current(),
        connections,
        connector,
    );
    let app = tauri::test::mock_app();
    let window = tauri::WindowBuilder::new(&app, INSIGHTS_WINDOW).build().expect("window");
    let registered = service
        .insert(service.scope(INSIGHTS_WINDOW.to_owned(), service_window()))
        .await
        .expect("registered window");
    let windows = RemoteWindowRegistry::default();
    windows.insert(INSIGHTS_WINDOW.to_owned(), registered.clone()).expect("registry");
    let sql = store::open_peer_sql_store(directory.path()).expect("SQL store");
    let instance = store::CacheInstance::cli().expect("cache instance");
    let (cache, _) = store::open_cache_store(directory.path(), &instance).expect("cache store");
    assert!(app.manage(service.clone()));
    assert!(app.manage(windows));
    assert!(app.manage(Arc::new(sql)));
    assert!(app.manage(Arc::new(cache)));

    let intent = shared_types::remote_connect::decode_remote_connect_intent(INSIGHTS_INTENT)
        .expect("intent");
    release.notify_one();
    let catalog = service.connect(&registered, intent).await.expect("connected session");
    let endpoint = catalog.repositories()[0].endpoint().to_owned();
    let denied_endpoint = endpoint.replace(FIXTURE_REPO_GRANT, OUT_OF_SCOPE_GRANT);
    assert_ne!(denied_endpoint, endpoint);
    let denied = crate::repository_insights_commands::repository_pr_insights_command(
        denied_endpoint,
        window.clone(),
        app.state::<super::service::RemoteConnectionService>().inner(),
        app.state::<RemoteWindowRegistry>().inner(),
        app.state::<Arc<store::SqlStore>>().inner(),
        app.state::<Arc<store::StoreHandle>>().inner(),
    )
    .await
    .expect_err("active session must refuse ungranted endpoint");
    assert_eq!(denied.code, IpcErrorCode::RepositoryNotInSession);

    let parsed = shared_types::endpoint::parse_repository_endpoint(&endpoint).expect("endpoint");
    let shared_types::RepositoryEndpoint::Remote { port, path, .. } = parsed else {
        panic!("fixture endpoint must be remote")
    };
    let different_host = shared_types::endpoint::repository_endpoint_uri(
        &shared_types::RepositoryEndpoint::Remote {
            host: OUT_OF_SCOPE_HOST.to_owned(),
            port,
            path,
        },
    )
    .expect("different host endpoint");
    assert_ne!(different_host, endpoint);
    let denied = crate::repository_insights_commands::repository_pr_insights_command(
        different_host,
        window.clone(),
        app.state::<super::service::RemoteConnectionService>().inner(),
        app.state::<RemoteWindowRegistry>().inner(),
        app.state::<Arc<store::SqlStore>>().inner(),
        app.state::<Arc<store::StoreHandle>>().inner(),
    )
    .await
    .expect_err("active session must refuse another host");
    assert_eq!(denied.code, IpcErrorCode::RepositoryNotInSession);

    let admitted = crate::repository_insights_commands::repository_pr_insights_command(
        endpoint.clone(),
        window.clone(),
        app.state::<super::service::RemoteConnectionService>().inner(),
        app.state::<RemoteWindowRegistry>().inner(),
        app.state::<Arc<store::SqlStore>>().inner(),
        app.state::<Arc<store::StoreHandle>>().inner(),
    )
    .await
    .expect("admitted session must return a state");
    assert!(matches!(
        admitted,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::SyncedData,
        }
    ));

    handler.0.repository_missing.store(true, Ordering::SeqCst);
    let missing = crate::repository_insights_commands::repository_pr_insights_command(
        endpoint.clone(),
        window.clone(),
        app.state::<super::service::RemoteConnectionService>().inner(),
        app.state::<RemoteWindowRegistry>().inner(),
        app.state::<Arc<store::SqlStore>>().inner(),
        app.state::<Arc<store::StoreHandle>>().inner(),
    )
    .await
    .expect("missing remote repository must be unavailable");
    assert!(matches!(
        missing,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::Repository,
        }
    ));

    let local_path = directory.path().join("local-repository");
    git2::Repository::init(&local_path).expect("local repository");
    let local_path = local_path.canonicalize().expect("canonical local repository");
    let local_identity = crate::ipc::dispatch::repository_identity_from_directory(&local_path)
        .expect("local identity");
    let local_identity_text = local_identity.as_str().to_owned();
    crate::ipc::dispatch::grant_repository_to_scope(
        local_identity,
        &local_path,
        workspace_runtime::repository_scope::GrantSource::UserDialog,
    )
    .expect("local repository granted");
    let moved_local = directory.path().join("moved-local-repository");
    std::fs::rename(&local_path, &moved_local).expect("local repository moved");
    let local = crate::repository_insights_commands::repository_pr_insights_state(
        local_path.to_str().expect("local path"),
        super::routing::RemoteRoute::labelled(
            INSIGHTS_WINDOW,
            &service,
            app.state::<RemoteWindowRegistry>().inner(),
        ),
        app.state::<Arc<store::SqlStore>>().inner(),
        app.state::<Arc<store::StoreHandle>>().inner(),
    )
    .await
    .expect("missing local repository must be unavailable");
    assert!(matches!(
        local,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::Repository,
        }
    ));
    crate::ipc::dispatch::remove_repository_grant(&local_identity_text)
        .expect("local grant removed");

    service.close_window(&registered).await.expect("closed session");
    let unavailable = crate::repository_insights_commands::repository_pr_insights_command(
        endpoint,
        window,
        app.state::<super::service::RemoteConnectionService>().inner(),
        app.state::<RemoteWindowRegistry>().inner(),
        app.state::<Arc<store::SqlStore>>().inner(),
        app.state::<Arc<store::StoreHandle>>().inner(),
    )
    .await
    .expect("closed session must be unavailable");
    assert!(matches!(
        unavailable,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::RemoteSession,
        }
    ));
    service.shutdown().await.expect("shutdown");
    for fixture in fixtures {
        fixture.joined().await;
    }
}

#[tokio::test]
async fn repository_pr_insights_reports_session_loss_after_peer_closes_during_read() {
    let (directory, connections) = isolated_arc_registry();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let read_started = Arc::new(tokio::sync::Notify::new());
    let handler = ReadFixture::default();
    *handler.0.read_started.lock().unwrap() = Some(Arc::clone(&read_started));
    let (connector, mut fixtures) = service_connector_with(
        Arc::clone(&connections),
        vec![handler],
        entered,
        Arc::clone(&release),
        0,
    )
    .await;
    assert_eq!(fixtures.len(), 1);
    let ServiceFixture { root: _root, server } = fixtures.pop().expect("server fixture");
    assert!(fixtures.is_empty());
    let service = super::service::RemoteConnectionService::with_connector(
        Handle::current(),
        connections,
        connector,
    );
    let registered = service
        .insert(service.scope(INSIGHTS_WINDOW.to_owned(), service_window()))
        .await
        .expect("registered window");
    let windows = RemoteWindowRegistry::default();
    windows.insert(INSIGHTS_WINDOW.to_owned(), registered.clone()).expect("registry");
    let intent = shared_types::remote_connect::decode_remote_connect_intent(INSIGHTS_INTENT)
        .expect("intent");
    release.notify_one();
    let catalog = service.connect(&registered, intent).await.expect("connected session");
    let endpoint = catalog.repositories()[0].endpoint().to_owned();
    let reader = service.clone();
    let read_window = registered.clone();
    let read_endpoint = endpoint.clone();
    let pending = tokio::spawn(async move {
        reader
            .request(
                &read_window,
                &read_endpoint,
                RepositoryOperation::Read(ReadOperation::Branches {}),
            )
            .await
    });
    tokio::time::timeout(WAIT, read_started.notified()).await.expect("read started");
    server.abort();
    let read = tokio::time::timeout(WAIT, pending).await.expect("read settled").expect("read task");
    assert!(matches!(read, Err(Error::RemotePeerClosed)));
    let closed = server.await.expect_err("server aborted");
    assert!(closed.is_cancelled());
    tokio::time::timeout(WAIT, async {
        loop {
            if matches!(
                service.admit_repository(&registered, &endpoint),
                Err(Error::RemotePeerClosed)
            ) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("session retired");
    let sql = Arc::new(store::open_peer_sql_store(directory.path()).expect("SQL store"));
    let instance = store::CacheInstance::cli().expect("cache instance");
    let (cache, _) = store::open_cache_store(directory.path(), &instance).expect("cache store");
    let route = super::routing::RemoteRoute::labelled(INSIGHTS_WINDOW, &service, &windows);
    let state = crate::repository_insights_commands::repository_pr_insights_state(
        &endpoint,
        route,
        &sql,
        &Arc::new(cache),
    )
    .await
    .expect("peer loss must be unavailable");
    assert!(matches!(
        state,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::RemoteSession,
        }
    ));
    let _shutdown = tokio::time::timeout(WAIT, service.shutdown()).await.expect("shutdown settled");
}
pub(super) struct Handler {
    effects: AtomicUsize,
    repository_missing: AtomicBool,
    sha: Mutex<String>,
    receiver: Mutex<Option<InvalidationReceiver>>,
    sink: InvalidationSink,
    welcome: Mutex<Option<ServerWelcome>>,
    clone_started: Mutex<Option<Arc<tokio::sync::Notify>>>,
    clone_release: Mutex<Option<Arc<tokio::sync::Notify>>>,
    read_started: Mutex<Option<Arc<tokio::sync::Notify>>>,
}
impl Default for Handler {
    fn default() -> Self {
        let (sink, receiver) = invalidation_channel();
        Self {
            effects: AtomicUsize::new(0),
            repository_missing: AtomicBool::new(false),
            sha: Mutex::new("a".repeat(40)),
            receiver: Mutex::new(Some(receiver)),
            sink,
            welcome: Mutex::new(None),
            clone_started: Mutex::new(None),
            clone_release: Mutex::new(None),
            read_started: Mutex::new(None),
        }
    }
}
impl Handler {
    fn publish(&self, sequence: u64, kind: InvalidationKind) {
        use shared_types::remote_events::{InvalidationMethod, RepositoryInvalidation};
        let welcome = self.welcome.lock().unwrap().clone().unwrap();
        let event = RepositoryInvalidation {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: InvalidationMethod::RepositoryInvalidated,
            session_id: welcome.session_id,
            incarnation: welcome.incarnation,
            grant_id: RemoteGrantId::try_from("fixture-grant-one".to_owned()).unwrap(),
            epoch: RequestId::new(1).unwrap(),
            sequence: RequestId::new(sequence).unwrap(),
            generation: RequestId::new(sequence).unwrap(),
            kind,
            head_oid: Some(self.sha.lock().unwrap().clone()),
            updated_refs: vec!["refs/heads/main".to_owned()],
            dirty_worktrees: Vec::new(),
            timestamp: RequestId::new(1).unwrap(),
        };
        self.sink
            .publish(PendingInvalidation::new(event, async { Ok(()) }, || Ok(())).unwrap())
            .unwrap();
    }
}
impl ReadHandler for Handler {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;
    fn session_opened(&self, welcome: &ServerWelcome) -> BackendResult<()> {
        *self.welcome.lock().unwrap() = Some(welcome.clone());
        Ok(())
    }
    fn session_closed(&self, _: &RemoteSessionId) {}
    fn take_invalidations(&self, _: &ServerWelcome) -> BackendResult<Option<InvalidationReceiver>> {
        Ok(self.receiver.lock().unwrap().take())
    }
    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from("fixture-host-grant-one".to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from("fixture-grant-one".to_owned())?,
                label: ProtocolText::try_from("Remote fixture".to_owned())?,
                repository_path: "/fixture/repository".to_owned(),
            }],
        }))
    }
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> BackendResult<RemoteGrantId> {
        let expected = if matches!(request.params, RepositoryOperation::HostClone(_)) {
            FIXTURE_HOST_GRANT
        } else {
            FIXTURE_REPO_GRANT
        };
        if request.grant_id.as_str() != expected {
            return Err(Error::RemoteTransport { reason: "unregistered fixture grant" });
        }
        Ok(request.grant_id.clone())
    }
    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }
    async fn execute(
        &self,
        _: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> BackendResult<Self::Output> {
        self.effects.fetch_add(1, Ordering::SeqCst);
        Err(Error::RemoteTransport { reason: "fixture operation outcome cannot be confirmed" })
    }
}

#[derive(Clone, Default)]
struct ReadFixture(Arc<Handler>);
impl ReadHandler for ReadFixture {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;
    fn session_opened(&self, welcome: &ServerWelcome) -> BackendResult<()> {
        self.0.session_opened(welcome)
    }
    fn session_closed(&self, session: &RemoteSessionId) {
        self.0.session_closed(session);
    }
    fn take_invalidations(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<InvalidationReceiver>> {
        self.0.take_invalidations(welcome)
    }
    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> BackendResult<Option<RepositoryGrants>> {
        self.0.repository_grants(welcome)
    }
    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> BackendResult<RemoteGrantId> {
        self.0.resolve_grant(request)
    }
    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }
    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> BackendResult<Self::Output> {
        if matches!(
            request.params,
            RepositoryOperation::ReadInLane { operation: ReadOperation::Remotes {}, .. }
        ) {
            self.0.effects.fetch_add(1, Ordering::SeqCst);
            if self.0.repository_missing.load(Ordering::SeqCst) {
                return Err(Error::RepositoryPathUnavailable {
                    path: Path::new(INSIGHTS_REPOSITORY_PATH).to_path_buf(),
                });
            }
            return Ok(RepositoryResult::Read(ReadResult::Remotes(Vec::new())));
        }
        if matches!(request.params, RepositoryOperation::Read(ReadOperation::Branches {})) {
            self.0.effects.fetch_add(1, Ordering::SeqCst);
            let read_started = self.0.read_started.lock().unwrap().clone();
            if let Some(started) = read_started {
                started.notify_one();
                std::future::pending::<()>().await;
            }
            return Ok(RepositoryResult::Read(ReadResult::Branches(vec![BranchRef {
                name: "main".into(),
                full_name: "refs/heads/main".into(),
                kind: RefKind::LocalBranch,
                remote_name: None,
                target_sha: self.0.sha.lock().unwrap().clone(),
                is_head: true,
                upstream: None,
                ahead: 0,
                behind: 0,
            }])));
        }
        if let RepositoryOperation::HostClone(operation) = &request.params {
            self.0.effects.fetch_add(1, Ordering::SeqCst);
            if matches!(operation, CloneOperation::Start(_)) {
                if let Some(started) = self.0.clone_started.lock().unwrap().clone() {
                    started.notify_one();
                }
                let release = self.0.clone_release.lock().unwrap().clone();
                if let Some(release) = release {
                    release.notified().await;
                }
            }
            return Ok(RepositoryResult::HostClone(match operation {
                CloneOperation::Start(clone_request) => CloneResult::Start(CloneStartOutcome {
                    job_id: RemoteCloneJobId::try_from(FIXTURE_CLONE_JOB_ID.to_owned()).unwrap(),
                    destination: clone_request.destination().clone(),
                }),
                CloneOperation::Cancel(job_id) => CloneResult::Cancel(CloneCancelOutcome {
                    job_id: job_id.clone(),
                    accepted: true,
                }),
            }));
        }
        self.0.execute(request, cancellation).await
    }
}

struct Fixture {
    root: tempfile::TempDir,
    handler: ReadFixture,
    server: JoinHandle<BackendResult<()>>,
    owned: FixtureOwnedConnection,
}
impl Fixture {
    async fn new() -> Self {
        Self::with_held_cleanup(false).await
    }
    async fn with_held_cleanup(held: bool) -> Self {
        Self::configured(held, None, 0).await
    }
    async fn configured(held: bool, stderr_holder: Option<&Path>, launcher_exit: u8) -> Self {
        let handler = ReadFixture::default();
        let (root, server, owned) =
            serve(handler.clone(), held, stderr_holder, launcher_exit).await;
        Self { root, handler, server, owned }
    }
}
async fn serve<H>(
    handler: H,
    held: bool,
    stderr_holder: Option<&Path>,
    launcher_exit: u8,
) -> (tempfile::TempDir, JoinHandle<BackendResult<()>>, FixtureOwnedConnection)
where
    H: ReadHandler<Operation = RepositoryOperation, Output = RepositoryResult>,
{
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let server = RemoteServer::new(
        handler,
        AuthSecret::from_bytes([9; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned()).unwrap(),
        ProtocolText::try_from("fixture".to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let (left, right) = tokio::net::UnixStream::pair().unwrap();
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let client = Client::connect_private_stream(
        right,
        &AuthSecret::from_bytes([9; 32]),
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned()).unwrap(),
            client_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        },
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let hosts = root.path().join("known_hosts");
    std::fs::write(&hosts, "populated fixture trust\n").unwrap();
    let ssh_binary = root.path().join("ssh-shim.sh");
    std::os::unix::fs::symlink(SSH_SHIM, &ssh_binary).unwrap();
    let helper = root.path().join("tunnel.py");
    let handoff = stderr_holder.map(|path| format!(
        "h=socket.socket(socket.AF_UNIX); h.settimeout(15); h.connect({})\nh.sendmsg([b'F'],[(socket.SOL_SOCKET,socket.SCM_RIGHTS,array.array('i',[2]))]); assert h.recv(1)==b'R'; h.close()\n",
        serde_json::to_string(path.to_str().unwrap()).unwrap())).unwrap_or_default();
    std::fs::write(&helper, format!("import array,os,socket,sys,time\n{handoff}a=sys.argv[1:]; p=a[a.index('-L')+1].split(':')[0]; pending=os.path.join(os.path.dirname(p),{TUNNEL_PENDING_SOCKET_BASENAME:?})\ns=socket.socket(socket.AF_UNIX); os.umask(0o177); s.bind(pending); s.listen(1); os.chmod(pending,0o600); os.rename(pending,p); s.settimeout(15)\nc,_=s.accept(); time.sleep(30)\n")).unwrap();
    std::fs::write(root.path().join("shim-python"), helper.to_str().unwrap()).unwrap();
    std::fs::write(root.path().join("shim-launcher-exit"), launcher_exit.to_string()).unwrap();
    if held {
        std::fs::write(root.path().join("shim-launcher-hold"), "armed").unwrap();
    }
    let (tunnel, stream) = SshTunnel::open(SshTunnelConfig {
        ssh_binary: ssh_binary.clone(),
        known_hosts: hosts.clone(),
        host: "fixture.example.test".into(),
        user: None,
        port: 22,
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
        remote_socket: "/run/fixture.sock".into(),
        startup_timeout: WAIT,
    })
    .await
    .unwrap();
    drop(stream);
    use shared_types::daemon_bootstrap::{
        BootstrapInstallDisposition, DaemonBootstrapReceipt, decode_bootstrap_request,
    };
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon","binaryVersion":"fixture",
        "protocolVersion":REMOTE_PROTOCOL_VERSION,"target":"x86_64-unknown-linux-musl","byteLength":1,"sha256":"a".repeat(64)});
    let request = decode_bootstrap_request(&serde_json::to_vec(&serde_json::json!({"schemaVersion":1,
        "managedHome":"/home/fixture","runtimeBase":"/tmp/gv-fixture","sessionId":"1".repeat(32),
        "artifactManifestJson":manifest.to_string(),"repositories":[{"label":"Fixture","path":"/repo"}]})).unwrap(), "fixture").unwrap();
    let receipt =
        DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed);
    let launcher = SshDaemonLauncher::start(
        SshLauncherConfig {
            ssh_binary,
            known_hosts: hosts,
            host: "fixture.example.test".into(),
            user: None,
            port: 22,
            pinned_host: None,
            pinned_proxy_command: None,
            pinned_proxy_jump: None,
            graceful_timeout: Duration::from_secs(3),
        },
        &receipt,
    )
    .unwrap();
    (
        root,
        serving,
        FixtureOwnedConnection {
            client,
            tunnel,
            launcher,
            expected_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        },
    )
}
async fn duplicate_identity(
    fixture: Fixture,
    welcome: ServerWelcome,
    catalog: RepositoryGrants,
) -> Fixture {
    let Fixture { root, handler, server, mut owned } = fixture;
    owned.client.shutdown().await.unwrap();
    tokio::time::timeout(WAIT, server).await.unwrap().unwrap().unwrap();
    let (left, right) = std::os::unix::net::UnixStream::pair().unwrap();
    left.set_read_timeout(Some(WAIT)).unwrap();
    left.set_write_timeout(Some(WAIT)).unwrap();
    right.set_nonblocking(true).unwrap();
    let serving = tokio::task::spawn_blocking(move || {
        use tokio_tungstenite::tungstenite::{
            Message, accept_hdr,
            handshake::server::{Callback, ErrorResponse, Request, Response},
        };
        struct FixtureAuthorization;
        impl Callback for FixtureAuthorization {
            fn on_request(
                self,
                request: &Request,
                response: Response,
            ) -> std::result::Result<Response, ErrorResponse> {
                assert!(
                    request.headers().get("authorization").is_some_and(|value| value.as_bytes()
                        == format!("Bearer {}", "09".repeat(32)).as_bytes())
                );
                Ok(response)
            }
        }
        let mut socket = accept_hdr(left, FixtureAuthorization).unwrap();
        let hello = socket.read().unwrap().into_text().unwrap();
        let hello = shared_types::remote_codec::decode_hello(hello.as_bytes()).unwrap();
        let mut welcome = welcome;
        welcome.client_nonce = hello.client_nonce.clone();
        let welcome = shared_types::remote_codec::encode_welcome(&welcome, &hello).unwrap();
        socket.send(Message::Text(String::from_utf8(welcome).unwrap().into())).unwrap();
        socket.send(Message::Text(serde_json::to_string(&catalog).unwrap().into())).unwrap();
        loop {
            match socket.read().unwrap() {
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => {}
                _ => panic!("rejected duplicate must not receive repository operations"),
            }
        }
        Ok(())
    });
    owned.client = Client::connect_private_stream(
        tokio::net::UnixStream::from_std(right).unwrap(),
        &AuthSecret::from_bytes([9; 32]),
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned()).unwrap(),
            client_version: ProtocolText::try_from("fixture".to_owned()).unwrap(),
        },
        TransportLimits::default(),
    )
    .await
    .unwrap();
    Fixture { root, handler, server: serving, owned }
}

type SessionKey = (String, String);
type EndpointIdentity = (SessionKey, String);
#[derive(Debug, PartialEq, Eq)]
struct RegistrySnapshot {
    sessions: std::collections::BTreeSet<SessionKey>,
    endpoints: std::collections::BTreeMap<String, EndpointIdentity>,
}
fn snapshot(registry: &RemoteConnections) -> RegistrySnapshot {
    let state = lock(&registry.state).unwrap();
    RegistrySnapshot {
        sessions: state.sessions.keys().cloned().collect(),
        endpoints: state
            .endpoints
            .iter()
            .map(|(endpoint, binding)| {
                (
                    endpoint.clone(),
                    (session_key(&binding.session.catalog), binding.grant.as_str().to_owned()),
                )
            })
            .collect(),
    }
}

#[test]
fn retired_cleanup_error_retention_is_bounded_and_reports_overflow() {
    let mut unreported = HashMap::new();
    for index in 0..MAX_RETAINED_CLEANUP_ERRORS {
        retain_unreported(
            &mut unreported,
            (format!("session-{index}"), "incarnation".to_owned()),
            ConnectError::SupervisorStopped,
        )
        .unwrap();
    }
    assert_eq!(unreported.len(), MAX_RETAINED_CLEANUP_ERRORS);

    let overflow = retain_unreported(
        &mut unreported,
        ("overflow-session".to_owned(), "incarnation".to_owned()),
        ConnectError::SupervisorStopped,
    );

    assert!(matches!(overflow, Err(ConnectError::CleanupRetentionLimitReached)));
    assert_eq!(unreported.len(), MAX_RETAINED_CLEANUP_ERRORS);
}
async fn assert_branch(
    registry: &RemoteConnections,
    owner: &RemoteWindow,
    endpoint: &str,
    sha: &str,
) {
    let response = registry
        .request(owner, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .unwrap();
    let RpcResponse::Success(success) = response else { panic!("live fixture read required") };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("branches required")
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].target_sha, sha);
}

struct StderrHolder {
    root: tempfile::TempDir,
    child: tokio::process::Child,
}
impl StderrHolder {
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("holder.py");
        std::fs::write(
            &script,
            r#"import array,os,select,socket,sys
root=sys.argv[1]
s=socket.socket(socket.AF_UNIX); s.bind(root+'/control.sock'); s.listen(1); s.settimeout(30)
c,_=s.accept(); c.settimeout(30)
message,ancillary,_,_=c.recvmsg(1,socket.CMSG_SPACE(array.array('i').itemsize))
assert message==b'F' and len(ancillary)==1
level,kind,data=ancillary[0]; assert level==socket.SOL_SOCKET and kind==socket.SCM_RIGHTS
fds=array.array('i'); fds.frombytes(data); assert len(fds)==1
with open(root+'/retained','wb') as output: output.write(b'retained')
c.sendall(b'R'); c.close(); s.close()
try:
    ready,_,_=select.select([sys.stdin.buffer],[],[],30)
    assert ready and sys.stdin.buffer.read(1)==b''
finally:
    os.close(fds[0])
with open(root+'/released','wb') as output: output.write(b'released')
"#,
        )
        .unwrap();
        let child = tokio::process::Command::new("python3")
            .arg(&script)
            .arg(root.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        tokio::time::timeout(WAIT, async {
            while !root.path().join("control.sock").exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        Self { root, child }
    }
    async fn finish(mut self) {
        assert_eq!(std::fs::read(self.root.path().join("retained")).unwrap(), b"retained");
        drop(self.child.stdin.take());
        let status = tokio::time::timeout(WAIT, self.child.wait()).await.unwrap().unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read(self.root.path().join("released")).unwrap(), b"released");
    }
}

async fn await_closed(root: &Path, server: JoinHandle<BackendResult<()>>) {
    await_closed_result(root, server).await.unwrap();
}

async fn await_closed_result(
    root: &Path,
    server: JoinHandle<BackendResult<()>>,
) -> BackendResult<()> {
    let marker = root.join("launcher-done");
    let observed = tokio::time::timeout(WAIT, async {
        loop {
            match std::fs::read(&marker) {
                Ok(content) if content == b"done" => break content,
                Ok(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(Duration::from_millis(5)).await
                }
                Err(error) => panic!("failed reading {marker:?}: {error}"),
            }
        }
    })
    .await;
    let Ok(content) = observed else {
        panic!("launcher-done did not settle to \"done\" within {WAIT:?}")
    };
    assert_eq!(content, b"done");
    let Ok(joined) = tokio::time::timeout(WAIT, server).await else {
        panic!("server task did not join within {WAIT:?}")
    };
    let Ok(result) = joined else { panic!("server task panicked: {joined:?}") };
    result
}

#[tokio::test]
async fn only_catalog_endpoints_route_and_unknown_mutation_outcomes_remain_typed() {
    let Fixture { root, handler, server, owned } = Fixture::new().await;
    let (_app_data, registry) = isolated_registry();
    let (owner, emitted) = window();
    let publication = registry
        .prepare_fixture_with_status(
            &Handle::current(),
            &owner,
            owned,
            ResourceBundleStatus::Available,
        )
        .await
        .unwrap();
    let endpoint = publication.session.catalog.repositories()[0].endpoint().to_owned();
    let uncommitted = registry
        .request(&owner, &endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await;
    assert!(matches!(uncommitted, Err(Error::RemoteSessionUnavailable)));
    let catalog = publication.commit().unwrap();
    assert_eq!(catalog.resource_bundle_status(), ResourceBundleStatus::Available);
    assert_eq!(catalog.repositories().len(), 1);
    assert_eq!(catalog.repositories()[0].label().as_str(), "Remote fixture");
    let operation = RepositoryOperation::Read(ReadOperation::Branches {});
    let local = registry.request(&owner, "/local/repository", operation.clone()).await;
    assert!(matches!(
        local,
        Err(Error::RemoteTransport { reason: "local endpoint cannot use remote routing" })
    ));
    let unknown = registry.request(&owner, "remote://unknown/repository", operation.clone()).await;
    assert!(matches!(unknown, Err(Error::RepositoryNotInSession { path: None })));
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 0);
    let result = registry.request(&owner, &endpoint, operation).await.unwrap();
    let RpcResponse::Success(success) = result else { panic!("expected populated branch result") };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("wrong result")
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].name, "main");
    assert_eq!(branches[0].target_sha, "a".repeat(40));
    let result = registry
        .request(
            &owner,
            &endpoint,
            RepositoryOperation::Mutation(MutationOperation::StageFile { path: "file.txt".into() }),
        )
        .await
        .unwrap();
    let RpcResponse::Failure(failure) = result else { panic!("mutation uncertainty was lost") };
    assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
    assert_eq!(failure.grant_id.as_str(), "fixture-grant-one");
    assert!(failure.id.value() > success.id.value());
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 2);
    registry.shutdown().await.unwrap();
    let after_shutdown = registry
        .request(&owner, &endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await;
    let Err(error) = after_shutdown else { panic!("closed registry must refuse routing") };
    assert!(matches!(error, Error::RemotePeerClosed));
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 2);
    {
        let events = emitted.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["endpoint"], endpoint);
        assert_eq!(events[0]["event"]["reason"], "requested");
    }
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn non_read_routes_classify_scope_and_retired_sessions() {
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let (_app_data, registry) = isolated_registry();
    let (owner, _) = window();
    let (foreign, _) = window();
    let catalog = registry
        .prepare_fixture(&Handle::current(), &owner, owned)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let endpoint = catalog.repositories()[0].endpoint();
    let mutation =
        RepositoryOperation::Mutation(MutationOperation::StageFile { path: "file.txt".into() });
    let transport = workspace_runtime::transport::TransportOperation::Fetch {
        request: shared_types::FetchRequest {
            remote_name: "origin".to_owned(),
            refspecs: vec![],
            prune: false,
            download_tags: false,
        },
    };
    let unknown = registry.request(&owner, "remote://unknown/repository", mutation.clone()).await;
    assert!(matches!(unknown, Err(Error::RepositoryNotInSession { .. })));
    let foreign_mutation = registry.request(&foreign, endpoint, mutation.clone()).await;
    assert!(matches!(foreign_mutation, Err(Error::RepositoryNotInSession { .. })));
    let foreign_transport =
        registry.request_transport(&foreign, endpoint, None, transport.clone()).await;
    assert!(matches!(foreign_transport, Err(Error::RepositoryNotInSession { .. })));
    registry.shutdown().await.unwrap();
    let retired_mutation = registry.request(&owner, endpoint, mutation).await;
    assert!(matches!(retired_mutation, Err(Error::RemoteSessionUnavailable)));
    let retired_transport = registry.request_transport(&owner, endpoint, None, transport).await;
    assert!(matches!(retired_transport, Err(Error::RemoteSessionUnavailable)));
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn remote_command_refuses_local_endpoint() {
    let (_app_data, registry) = isolated_registry();
    let (owner, _emitted) = window();
    let operation = RepositoryOperation::Read(ReadOperation::Branches {});
    let error = registry.request(&owner, "/local/repository", operation).await;
    let Err(error) = error else { panic!("local endpoint must be refused before routing") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, "local endpoint cannot use remote routing");
}

#[tokio::test]
async fn dropping_uncommitted_publication_retires_routes_and_keeps_cleanup_owned() {
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let (_app_data, registry) = isolated_registry();
    let (owner, events) = window();
    let publication = registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap();
    let session = Arc::clone(&publication.session);
    let endpoint = session.catalog.repositories()[0].endpoint().to_owned();
    assert_eq!(lock(&registry.state).unwrap().endpoints.len(), 1);
    drop(publication);
    let dropped = registry
        .request(&owner, &endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await;
    let Err(error) = dropped else { panic!("dropped publication must refuse routing") };
    assert!(matches!(error, Error::RemoteSessionUnavailable));
    tokio::time::timeout(WAIT, session.observe()).await.unwrap().unwrap();
    assert!(lock(&registry.state).unwrap().endpoints.is_empty());
    assert!(events.lock().unwrap().is_empty());
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn closed_registry_rejection_publishes_nothing_and_joins_actual_resources() {
    let (_app_data, registry) = isolated_registry();
    registry.shutdown().await.unwrap();
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let (owner, events) = window();
    let rejected = registry.prepare_fixture(&Handle::current(), &owner, owned).await;
    let Err(error) = rejected else { panic!("closed registry must refuse preparation") };
    let ConnectError::Protocol(Error::RemoteTransport { reason }) = error else {
        panic!("expected Protocol(RemoteTransport), got {error:?}")
    };
    assert_eq!(reason, "remote registry closed or full");
    {
        let state = lock(&registry.state).unwrap();
        assert!(state.sessions.is_empty());
        assert!(state.endpoints.is_empty());
    }
    assert!(events.lock().unwrap().is_empty());
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn closing_one_window_preserves_other_populated_route_and_bound_disconnect() {
    let (_app_data, registry) = isolated_registry();
    let (owner_a, events_a) = window();
    let (owner_b, events_b) = window();
    let Fixture { root: root_a, server: server_a, owned: owned_a, handler: handler_a } =
        Fixture::new().await;
    let Fixture { root: root_b, server: server_b, owned: owned_b, handler: handler_b } =
        Fixture::new().await;
    let a = registry
        .prepare_fixture(&Handle::current(), &owner_a, owned_a)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let b = registry
        .prepare_fixture(&Handle::current(), &owner_b, owned_b)
        .await
        .unwrap()
        .commit()
        .unwrap();
    assert_ne!(a.repositories()[0].endpoint(), b.repositories()[0].endpoint());
    assert_eq!(lock(&registry.state).unwrap().endpoints.len(), 2);
    let cross_window = registry
        .request(
            &owner_b,
            a.repositories()[0].endpoint(),
            RepositoryOperation::Read(ReadOperation::Branches {}),
        )
        .await;
    assert!(matches!(cross_window, Err(Error::RepositoryNotInSession { path: None })));
    assert_eq!(handler_a.0.effects.load(Ordering::SeqCst), 0);
    *handler_b.0.sha.lock().unwrap() = "b".repeat(40);
    handler_a.0.publish(WIDE_GENERATION, InvalidationKind::ResyncRequired);
    handler_b.0.publish(u64::MAX, InvalidationKind::ResyncRequired);
    tokio::time::timeout(WAIT, async {
        while events_a.lock().unwrap().len() != 1 || events_b.lock().unwrap().len() != 1 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(events_a.lock().unwrap()[0]["endpoint"], a.repositories()[0].endpoint());
    assert_eq!(events_b.lock().unwrap()[0]["endpoint"], b.repositories()[0].endpoint());
    for events in [&events_a, &events_b] {
        let observed = events.lock().unwrap();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0]["event"]["type"], "invalidated");
        assert_eq!(observed[0]["event"]["kind"], "resyncRequired");
    }
    assert_eq!(events_a.lock().unwrap()[0]["event"]["sequence"], FIRST_INVALIDATION_SEQUENCE);
    assert_eq!(events_b.lock().unwrap()[0]["event"]["sequence"], FIRST_INVALIDATION_SEQUENCE);
    assert_eq!(events_a.lock().unwrap()[0]["event"]["generation"], WIDE_GENERATION.to_string());
    assert_eq!(events_b.lock().unwrap()[0]["event"]["generation"], u64::MAX.to_string());
    assert_eq!(events_a.lock().unwrap()[0]["sessionId"], a.session_id().as_str());
    assert_eq!(events_b.lock().unwrap()[0]["sessionId"], b.session_id().as_str());
    assert_eq!(events_a.lock().unwrap()[0]["incarnation"], a.incarnation().as_str());
    assert_eq!(events_b.lock().unwrap()[0]["incarnation"], b.incarnation().as_str());
    registry.close_window(&owner_a).await.unwrap();
    let after_close = registry
        .request(
            &owner_a,
            a.repositories()[0].endpoint(),
            RepositoryOperation::Read(ReadOperation::Branches {}),
        )
        .await;
    assert!(matches!(after_close, Err(Error::RemotePeerClosed)));
    let response = registry
        .request(
            &owner_b,
            b.repositories()[0].endpoint(),
            RepositoryOperation::Read(ReadOperation::Branches {}),
        )
        .await
        .unwrap();
    let RpcResponse::Success(success) = response else { panic!("live B response required") };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("B branches required")
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].target_sha, "b".repeat(40));
    assert_eq!(events_a.lock().unwrap().len(), 2);
    assert_eq!(events_b.lock().unwrap().len(), 1);
    registry.close_window(&owner_b).await.unwrap();
    assert_eq!(events_b.lock().unwrap().len(), 2);
    assert_eq!(events_a.lock().unwrap()[0]["endpoint"], a.repositories()[0].endpoint());
    assert_eq!(events_b.lock().unwrap()[0]["endpoint"], b.repositories()[0].endpoint());
    await_closed(root_a.path(), server_a).await;
    await_closed(root_b.path(), server_b).await;
}

#[tokio::test]
async fn cancelled_shutdown_observer_retains_actual_owned_cleanup_for_retry() {
    let Fixture { root, server, owned, .. } = Fixture::with_held_cleanup(true).await;
    let (_app_data, registry) = isolated_arc_registry();
    let (owner, _) = window();
    let catalog = registry
        .prepare_fixture(&Handle::current(), &owner, owned)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let stopping = registry.clone();
    let first = tokio::spawn(async move { stopping.shutdown().await });
    tokio::time::timeout(WAIT, async {
        while !root.path().join("launcher-stopping").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert_eq!(lock(&registry.state).unwrap().sessions.len(), 1);
    let mid_shutdown = registry
        .request(
            &owner,
            catalog.repositories()[0].endpoint(),
            RepositoryOperation::Read(ReadOperation::Branches {}),
        )
        .await;
    let Err(error) = mid_shutdown else { panic!("registry mid-shutdown must refuse routing") };
    assert!(matches!(error, Error::RemotePeerClosed));
    let pending = tokio::time::timeout(Duration::from_millis(20), registry.shutdown()).await;
    std::fs::write(root.path().join("launcher-release"), "release").unwrap();
    assert!(pending.is_err());
    tokio::time::timeout(WAIT, registry.shutdown()).await.unwrap().unwrap();
    assert!(lock(&registry.state).unwrap().sessions.is_empty());
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn emission_failure_still_joins_all_actual_cleanup_phases() {
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let socket_directory = owned.tunnel.local_socket().parent().unwrap().to_path_buf();
    assert!(socket_directory.is_dir());
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let owner = RemoteWindow {
        identity: Arc::new(()),
        closed: Arc::new(AtomicBool::new(false)),
        emit: Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            Err(refused("fixture emitter refusal"))
        }),
        emit_clone_progress: Arc::new(|_frame| Ok(())),
        outputs: Arc::default(),
    };
    let (_app_data, registry) = isolated_registry();
    registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap().commit().unwrap();
    let result = registry.shutdown().await;
    assert!(matches!(
        result,
        Err(ConnectError::Protocol(Error::RemoteTransport { reason: "fixture emitter refusal" }))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!socket_directory.exists());
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn abandoned_candidates_are_observed_before_capacity_is_reused() {
    let (_app_data, registry) = isolated_registry();
    let (owner, _) = window();
    for _ in 0..=MAX_CONNECTIONS {
        let Fixture { root, server, owned, .. } = Fixture::new().await;
        let publication =
            registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap();
        let session = publication.session.clone();
        assert_eq!(lock(&registry.state).unwrap().sessions.len(), 1);
        drop(publication);
        tokio::time::timeout(WAIT, async {
            while session.alive.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        await_closed(root.path(), server).await;
    }
    registry.reap_finished().await.unwrap();
    assert!(lock(&registry.state).unwrap().sessions.is_empty());
    assert!(lock(&registry.state).unwrap().endpoints.is_empty());
}

#[tokio::test]
async fn panicked_emitter_retirement_removes_retained_endpoint_bindings() {
    let Fixture { root, server, owned, handler } = Fixture::new().await;
    let (_app_data, registry) = isolated_registry();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let owner = RemoteWindow {
        identity: Arc::new(()),
        closed: Arc::new(AtomicBool::new(false)),
        emit: Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            panic!("fixture emitter panic");
        }),
        emit_clone_progress: Arc::new(|_frame| Ok(())),
        outputs: Arc::default(),
    };
    let publication = registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap();
    let session = publication.session.clone();
    let catalog = publication.commit().unwrap();
    let endpoint = catalog.repositories()[0].endpoint();
    assert_eq!(lock(&registry.state).unwrap().endpoints.len(), 1);
    let response = registry
        .request(&owner, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await
        .unwrap();
    let RpcResponse::Success(success) = response else { panic!("populated response required") };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("branches required")
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].target_sha, "a".repeat(40));
    handler.0.publish(1, InvalidationKind::Changed);
    tokio::time::timeout(WAIT, async {
        while session.alive.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::timeout(WAIT, async {
        while !lock(&registry.state).unwrap().endpoints.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let refused = registry
        .request(&owner, endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await;
    assert!(matches!(refused, Err(Error::RemotePeerClosed)));
    assert!(matches!(registry.reap_finished().await, Err(ConnectError::SupervisorStopped)));
    assert!(lock(&registry.state).unwrap().sessions.is_empty());
    assert!(lock(&registry.state).unwrap().endpoints.is_empty());
    drop(session);
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn cancelled_aggregate_observer_preserves_prior_failure_while_later_cleanup_is_held() {
    let (_app_data, registry) = isolated_arc_registry();
    let Fixture { root: root_a, server: server_a, owned: owned_a, .. } = Fixture::new().await;
    let Fixture { root: root_b, server: server_b, owned: owned_b, .. } =
        Fixture::with_held_cleanup(true).await;
    let owner_a = RemoteWindow {
        identity: Arc::new(()),
        closed: Arc::new(AtomicBool::new(false)),
        emit: Arc::new(|_| Err(refused("first cleanup failure retained"))),
        emit_clone_progress: Arc::new(|_frame| Ok(())),
        outputs: Arc::default(),
    };
    let (owner_b, _) = window();
    let a = registry.prepare_fixture(&Handle::current(), &owner_a, owned_a).await.unwrap();
    let session_a = a.session.clone();
    a.commit().unwrap();
    let b = registry.prepare_fixture(&Handle::current(), &owner_b, owned_b).await.unwrap();
    let session_b = b.session.clone();
    b.commit().unwrap();
    assert_eq!(lock(&registry.state).unwrap().sessions.len(), 2);
    session_a.request_stop();
    session_b.request_stop();
    let observing = registry.clone();
    let first =
        tokio::spawn(async move { observing.observe_sessions(vec![session_a, session_b]).await });
    tokio::time::timeout(WAIT, async {
        while lock(&registry.state).unwrap().sessions.len() != 1
            || !root_b.path().join("launcher-stopping").exists()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert!(tokio::time::timeout(Duration::from_millis(20), registry.shutdown()).await.is_err());
    std::fs::write(root_b.path().join("launcher-release"), "release").unwrap();
    let result = tokio::time::timeout(WAIT, registry.shutdown()).await.unwrap();
    assert!(matches!(
        result,
        Err(ConnectError::Protocol(Error::RemoteTransport {
            reason: "first cleanup failure retained"
        }))
    ));
    assert!(lock(&registry.state).unwrap().sessions.is_empty());
    assert!(lock(&registry.state).unwrap().endpoints.is_empty());
    await_closed(root_a.path(), server_a).await;
    await_closed(root_b.path(), server_b).await;
}

#[tokio::test]
async fn tunnel_timeout_and_launcher_exit_both_survive_observed_cleanup() {
    let mut holder = StderrHolder::start().await;
    let Fixture { root, server, owned, handler } =
        Fixture::configured(false, Some(&holder.root.path().join("control.sock")), 125).await;
    let socket_directory = owned.tunnel.local_socket().parent().unwrap().to_path_buf();
    assert_eq!(std::fs::read(holder.root.path().join("retained")).unwrap(), b"retained");
    let (_app_data, registry) = isolated_registry();
    let (owner, events) = window();
    let catalog = registry
        .prepare_fixture(&Handle::current(), &owner, owned)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let response = registry
        .request(
            &owner,
            catalog.repositories()[0].endpoint(),
            RepositoryOperation::Read(ReadOperation::Branches {}),
        )
        .await
        .unwrap();
    let RpcResponse::Success(success) = response else { panic!("live fixture read required") };
    let RepositoryResult::Read(ReadResult::Branches(branches)) = success.result else {
        panic!("branches required")
    };
    assert_eq!(branches.len(), 1);
    assert_eq!(branches[0].target_sha, "a".repeat(40));
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 1);
    let result = tokio::time::timeout(WAIT, registry.shutdown()).await.unwrap();
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(
        result.as_ref().expect_err("shutdown must retain both errors"),
    );
    assert_eq!(public.code(), shared_types::remote_connect::RemoteConnectFailureCode::TunnelFailed);
    assert_eq!(
        public.cleanup_code(),
        Some(shared_types::remote_connect::RemoteConnectFailureCode::ProcessExited)
    );
    let Err(ConnectError::CleanupFailed { primary, cleanup }) = result else {
        panic!("both concrete cleanup failures required")
    };
    assert!(matches!(
        *primary,
        ConnectError::Tunnel(shared_errors::SshTunnelError::CleanupTimeout)
    ));
    assert!(matches!(
        *cleanup,
        ConnectError::Exited { phase: RemoteConnectPhase::Launch, code: Some(125) }
    ));
    assert_eq!(std::fs::read(root.path().join("launcher-done")).unwrap(), b"done");
    assert!(holder.child.try_wait().unwrap().is_none());
    holder.finish().await;
    tokio::time::timeout(WAIT, async {
        while socket_directory.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(events.lock().unwrap().len(), 1);
    assert!(lock(&registry.state).unwrap().sessions.is_empty());
    assert!(lock(&registry.state).unwrap().endpoints.is_empty());
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn duplicate_authenticated_session_refuses_atomically_and_joins_rejected_resources() {
    let (_app_data, registry) = isolated_registry();
    let (owner, events) = window();
    let Fixture { root, server, owned, handler } = Fixture::new().await;
    let welcome = owned.client.welcome().clone();
    let grants = owned.client.repository_grants().clone();
    let catalog = registry
        .prepare_fixture(&Handle::current(), &owner, owned)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let endpoint = catalog.repositories()[0].endpoint();
    assert_branch(&registry, &owner, endpoint, &"a".repeat(40)).await;
    let before = snapshot(&registry);
    assert_eq!(before.sessions.len(), 1);
    assert_eq!(before.endpoints.len(), 1);
    let Fixture {
        root: rejected_root,
        server: rejected_server,
        owned: rejected_owned,
        handler: rejected_handler,
    } = duplicate_identity(Fixture::new().await, welcome, grants).await;
    let rejected_socket = rejected_owned.tunnel.local_socket().parent().unwrap().to_path_buf();
    let rejected = registry.prepare_fixture(&Handle::current(), &owner, rejected_owned).await;
    assert!(matches!(
        rejected,
        Err(ConnectError::Protocol(Error::RemoteTransport {
            reason: "remote session already registered"
        }))
    ));
    assert_eq!(snapshot(&registry), before);
    assert!(!rejected_socket.exists());
    assert_eq!(rejected_handler.0.effects.load(Ordering::SeqCst), 0);
    await_closed(rejected_root.path(), rejected_server).await;
    assert_branch(&registry, &owner, endpoint, &"a".repeat(40)).await;
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 2);
    assert!(events.lock().unwrap().is_empty());
    registry.shutdown().await.unwrap();
    assert_eq!(events.lock().unwrap().len(), 1);
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn full_registry_refuses_without_partial_bindings_or_disturbing_populated_routes() {
    let (_app_data, registry) = isolated_registry();
    let (owner, events) = window();
    let mut registered = Vec::new();
    for index in 0..MAX_CONNECTIONS {
        let Fixture { root, server, owned, handler } = Fixture::new().await;
        let sha = format!("{:040x}", index + 1);
        *handler.0.sha.lock().unwrap() = sha.clone();
        let catalog = registry
            .prepare_fixture(&Handle::current(), &owner, owned)
            .await
            .unwrap()
            .commit()
            .unwrap();
        registered.push((
            root,
            server,
            handler,
            catalog.repositories()[0].endpoint().to_owned(),
            sha,
        ));
    }
    let before = snapshot(&registry);
    assert_eq!(before.sessions.len(), MAX_CONNECTIONS);
    assert_eq!(before.endpoints.len(), MAX_CONNECTIONS);
    let Fixture { root, server, owned, handler } = Fixture::new().await;
    let rejected_catalog = RemoteConnectionCatalog::from_authenticated(
        owned.client.welcome(),
        owned.client.repository_grants(),
        &owned.expected_version,
    )
    .unwrap();
    assert_eq!(rejected_catalog.repositories().len(), 1);
    let rejected_endpoint = rejected_catalog.repositories()[0].endpoint();
    assert!(!before.endpoints.contains_key(rejected_endpoint));
    let rejected_socket = owned.tunnel.local_socket().parent().unwrap().to_path_buf();
    let rejected = registry.prepare_fixture(&Handle::current(), &owner, owned).await;
    assert!(matches!(
        rejected,
        Err(ConnectError::Protocol(Error::RemoteTransport {
            reason: "remote registry closed or full"
        }))
    ));
    assert_eq!(snapshot(&registry), before);
    let never_registered = registry
        .request(&owner, rejected_endpoint, RepositoryOperation::Read(ReadOperation::Branches {}))
        .await;
    assert!(matches!(never_registered, Err(Error::RepositoryNotInSession { path: None })));
    assert!(!rejected_socket.exists());
    assert_eq!(handler.0.effects.load(Ordering::SeqCst), 0);
    await_closed(root.path(), server).await;
    assert_eq!(registered.len(), MAX_CONNECTIONS);
    for (_, _, handler, endpoint, sha) in &registered {
        assert_branch(&registry, &owner, endpoint, sha).await;
        assert_eq!(handler.0.effects.load(Ordering::SeqCst), 1);
    }
    registry.shutdown().await.unwrap();
    assert_eq!(events.lock().unwrap().len(), MAX_CONNECTIONS);
    assert!(snapshot(&registry).sessions.is_empty());
    assert!(snapshot(&registry).endpoints.is_empty());
    for (root, server, _, _, _) in registered {
        await_closed(root.path(), server).await;
    }
}

struct FixtureOwnedConnection {
    client: Client,
    tunnel: SshTunnel,
    launcher: SshDaemonLauncher,
    expected_version: ProtocolText,
}
pub(super) fn isolated_registry() -> (tempfile::TempDir, RemoteConnections) {
    let directory = tempfile::tempdir().unwrap();
    let registry = RemoteConnections::with_loss_log(Arc::new(RemoteLossLog::at(
        directory.path().to_path_buf(),
        gitvane_core::remote_loss::DEFAULT_ROTATION,
    )));
    (directory, registry)
}

pub(super) fn isolated_arc_registry() -> (tempfile::TempDir, Arc<RemoteConnections>) {
    let (directory, registry) = isolated_registry();
    (directory, Arc::new(registry))
}

#[test]
fn isolated_registry_removes_its_app_data_after_drop() {
    let (app_data, registry) = isolated_registry();
    let path = app_data.path().to_path_buf();
    assert!(path.is_dir());
    drop(registry);
    drop(app_data);
    assert!(!path.exists());
}

async fn closeable_peer(
    fixture: Fixture,
    response_bytes: Option<usize>,
) -> (Fixture, std::sync::mpsc::Sender<tokio_tungstenite::tungstenite::Message>) {
    let Fixture { root, handler, server, mut owned } = fixture;
    let mut welcome = owned.client.welcome().clone();
    if let Some(response_bytes) = response_bytes {
        welcome.response_bytes = response_bytes;
    }
    let catalog = owned.client.repository_grants().clone();
    owned.client.shutdown().await.unwrap();
    tokio::time::timeout(WAIT, server).await.unwrap().unwrap().unwrap();
    let (left, right) = std::os::unix::net::UnixStream::pair().unwrap();
    left.set_read_timeout(Some(WAIT)).unwrap();
    left.set_write_timeout(Some(WAIT)).unwrap();
    right.set_nonblocking(true).unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let serving = tokio::task::spawn_blocking(move || {
        use tokio_tungstenite::tungstenite::{
            accept_hdr,
            handshake::server::{Callback, ErrorResponse, Request, Response},
        };
        struct FixtureAuthorization;
        impl Callback for FixtureAuthorization {
            fn on_request(
                self,
                request: &Request,
                response: Response,
            ) -> std::result::Result<Response, ErrorResponse> {
                assert_eq!(
                    request.headers().get("authorization").unwrap().as_bytes(),
                    format!("Bearer {}", FIXTURE_AUTH_HEX.repeat(FIXTURE_AUTH_LENGTH)).as_bytes()
                );
                Ok(response)
            }
        }
        let mut socket = accept_hdr(left, FixtureAuthorization).unwrap();
        let hello = socket.read().unwrap().into_text().unwrap();
        let hello = shared_types::remote_codec::decode_hello(hello.as_bytes()).unwrap();
        let mut welcome = welcome;
        welcome.client_nonce = hello.client_nonce.clone();
        let welcome = shared_types::remote_codec::encode_welcome(&welcome, &hello).unwrap();
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                String::from_utf8(welcome).unwrap().into(),
            ))
            .unwrap();
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::to_string(&catalog).unwrap().into(),
            ))
            .unwrap();
        let frame = receiver.recv_timeout(WAIT).unwrap();
        socket.send(frame).unwrap();
        Ok(())
    });
    owned.client = Client::connect_private_stream(
        tokio::net::UnixStream::from_std(right).unwrap(),
        &AuthSecret::from_bytes([FIXTURE_AUTH_BYTE; FIXTURE_AUTH_LENGTH]),
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: HandshakeNonce::try_from(FIXTURE_CLIENT_NONCE.to_owned()).unwrap(),
            client_version: ProtocolText::try_from(FIXTURE_VERSION.to_owned()).unwrap(),
        },
        TransportLimits::default(),
    )
    .await
    .unwrap();
    (Fixture { root, handler, server: serving, owned }, sender)
}

async fn assert_emitted_loss(
    frame: impl FnOnce(&Client) -> tokio_tungstenite::tungstenite::Message,
    expected_limit: &str,
    response_bytes: Option<usize>,
) {
    let (app_data, registry) = isolated_registry();
    let (owner, events) = window();
    let (Fixture { root, server, owned, .. }, peer) =
        closeable_peer(Fixture::new().await, response_bytes).await;
    assert_eq!(owned.client.repository_grants().repositories.len(), 1);
    let frame = frame(&owned.client);
    let catalog = registry
        .prepare_fixture(&Handle::current(), &owner, owned)
        .await
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(catalog.repositories().len(), 1);
    peer.send(frame).unwrap();
    let event = tokio::time::timeout(WAIT, async {
        loop {
            let first = events.lock().unwrap().first().cloned();
            if let Some(event) = first {
                break event;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!events.lock().unwrap().is_empty());
    assert_eq!(event["endpoint"], catalog.repositories()[0].endpoint());
    assert_eq!(event["event"]["reason"], "transportLost");
    assert_eq!(event["event"]["cause"]["side"], "webSocket");
    assert_eq!(event["event"]["cause"]["limit"], expected_limit);
    assert!(event["event"]["cause"]["exitCode"].is_null());
    let app_data_path = app_data.path().to_path_buf();
    let path = app_data_path.join(gitvane_core::remote_loss::LOG_FILE_NAME);
    let written = std::fs::read_to_string(path).unwrap();
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 1);
    let record: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(record["sessionId"], catalog.session_id().as_str());
    assert_eq!(record["cause"], event["event"]["cause"]);
    assert!(registry.shutdown().await.is_err());
    await_closed(root.path(), server).await;
    drop(registry);
    drop(app_data);
    assert!(!app_data_path.exists());
}

#[tokio::test]
async fn peer_close_emits_and_records_the_classified_loss_cause() {
    assert_emitted_loss(
        |_| tokio_tungstenite::tungstenite::Message::Close(None),
        "peerClosed",
        None,
    )
    .await;
}

#[tokio::test]
async fn oversized_invalidation_emits_and_records_the_limit_cause() {
    use shared_types::remote_events::{
        InvalidationMethod, MAX_INVALIDATION_BYTES, RepositoryInvalidation,
    };
    assert_emitted_loss(
        |client| {
            let welcome = client.welcome();
            let invalidation = RepositoryInvalidation {
                jsonrpc: JsonRpcVersion::V2,
                protocol_version: REMOTE_PROTOCOL_VERSION,
                method: InvalidationMethod::RepositoryInvalidated,
                session_id: welcome.session_id.clone(),
                incarnation: welcome.incarnation.clone(),
                grant_id: client.repository_grants().repositories[0].grant_id.clone(),
                epoch: RequestId::new(FIRST_SEQUENCE).unwrap(),
                sequence: RequestId::new(FIRST_SEQUENCE).unwrap(),
                generation: RequestId::new(FIRST_SEQUENCE).unwrap(),
                kind: InvalidationKind::Changed,
                head_oid: None,
                updated_refs: vec![format!("refs/heads/{}", "x".repeat(MAX_INVALIDATION_BYTES))],
                dirty_worktrees: Vec::new(),
                timestamp: RequestId::new(FIRST_SEQUENCE).unwrap(),
            };
            let text = serde_json::to_string(&invalidation).unwrap();
            assert!(text.len() > MAX_INVALIDATION_BYTES);
            tokio_tungstenite::tungstenite::Message::Text(text.into())
        },
        "invalidationSize",
        None,
    )
    .await;
}

#[tokio::test]
async fn oversized_response_emits_and_records_the_frame_size_cause() {
    use shared_types::remote_protocol::{MIN_FRAME_BYTES, RemoteGitExit};

    assert_emitted_loss(
        |client| {
            let welcome = client.welcome();
            let response = RpcResponse::<RepositoryResult>::Failure(RpcErrorResponse {
                jsonrpc: JsonRpcVersion::V2,
                protocol_version: REMOTE_PROTOCOL_VERSION,
                session_id: welcome.session_id.clone(),
                incarnation: welcome.incarnation.clone(),
                id: RequestId::new(FIRST_SEQUENCE).unwrap(),
                grant_id: client.repository_grants().repositories[0].grant_id.clone(),
                error: RpcFailure {
                    code: RpcFailureCode::GitExit,
                    message: ProtocolText::try_from("fixture failure".to_owned()).unwrap(),
                    data: None,
                    git_exit: Some(RemoteGitExit {
                        exit_code: FIXTURE_GIT_EXIT_CODE,
                        stdout: "x".repeat(MIN_FRAME_BYTES + 1),
                        stderr: String::new(),
                        stdout_truncated: false,
                        stderr_truncated: false,
                    }),
                    typed: None,
                },
            });
            let text = serde_json::to_string(&response).unwrap();
            assert!(text.len() > MIN_FRAME_BYTES);
            tokio_tungstenite::tungstenite::Message::Text(text.into())
        },
        "frameSize",
        Some(MIN_FRAME_BYTES),
    )
    .await;
}

pub(super) enum DaemonOwner {
    Prepared(OwnedRemoteDaemon),
    Fixture { launcher: SshDaemonLauncher, expected_version: ProtocolText },
}
impl DaemonOwner {
    pub(super) fn expected_version(&self) -> &str {
        match self {
            Self::Prepared(daemon) => daemon.expected_version(),
            Self::Fixture { expected_version, .. } => expected_version.as_str(),
        }
    }
    pub(super) fn is_running(&self) -> bool {
        match self {
            Self::Prepared(daemon) => daemon.is_running(),
            Self::Fixture { launcher, .. } => launcher.is_running(),
        }
    }
    pub(super) fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Prepared(daemon) => daemon.exit_code(),
            Self::Fixture { launcher, .. } => launcher.exit_code(),
        }
    }
    pub(super) fn stderr_tail(&self) -> providers_remote::SshStderrTail {
        match self {
            Self::Prepared(daemon) => daemon.stderr_tail(),
            Self::Fixture { launcher, .. } => launcher.stderr_tail(),
        }
    }
    pub(super) async fn wait_for_exit(&mut self) -> ConnectResult<Option<i32>> {
        match self {
            Self::Prepared(daemon) => daemon.wait_for_exit().await,
            Self::Fixture { launcher, .. } => launcher.wait_for_exit().await,
        }
    }
    pub(super) async fn shutdown(self) -> ConnectResult<SshLauncherExit> {
        match self {
            Self::Prepared(daemon) => daemon.shutdown().await,
            Self::Fixture { launcher, .. } => launcher.shutdown().await,
        }
    }
}
impl RemoteConnections {
    async fn prepare_fixture(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        owned: FixtureOwnedConnection,
    ) -> ConnectResult<RemotePublication> {
        self.prepare_fixture_with_status(runtime, owner, owned, ResourceBundleStatus::Unknown).await
    }

    async fn prepare_fixture_with_status(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        owned: FixtureOwnedConnection,
        resource_bundle_status: ResourceBundleStatus,
    ) -> ConnectResult<RemotePublication> {
        let FixtureOwnedConnection { client, tunnel, launcher, expected_version } = owned;
        self.prepare_owned(
            runtime,
            owner,
            client,
            tunnel,
            DaemonOwner::Fixture { launcher, expected_version },
            ConnectedResources { resource_bundle_status, connected_destination: None },
        )
        .await
    }

    async fn prepare_fixture_with_destination(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        owned: FixtureOwnedConnection,
        destination: shared_types::remote_consent::RemoteDeploymentTarget,
    ) -> ConnectResult<RemotePublication> {
        let FixtureOwnedConnection { client, tunnel, launcher, expected_version } = owned;
        self.prepare_owned(
            runtime,
            owner,
            client,
            tunnel,
            DaemonOwner::Fixture { launcher, expected_version },
            ConnectedResources {
                resource_bundle_status: ResourceBundleStatus::Missing,
                connected_destination: Some(destination),
            },
        )
        .await
    }
}

pub(super) fn service_window() -> RemoteWindow {
    window().0
}

pub(super) struct ServiceFixture {
    pub(super) root: tempfile::TempDir,
    server: JoinHandle<BackendResult<()>>,
}
impl ServiceFixture {
    pub(super) async fn joined(self) {
        self.joined_result().await.unwrap();
    }
    pub(super) async fn joined_result(self) -> BackendResult<()> {
        await_closed_result(self.root.path(), self.server).await
    }
}
pub(super) async fn service_connector(
    registry: Arc<RemoteConnections>,
    count: usize,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    launcher_exit: u8,
) -> (super::service::Connector, Vec<ServiceFixture>) {
    let handlers = (0..count).map(|_| ReadFixture::default()).collect();
    service_connector_with(registry, handlers, entered, release, launcher_exit).await
}
pub(super) async fn service_connector_with_destination(
    registry: Arc<RemoteConnections>,
    destination: shared_types::remote_consent::RemoteDeploymentTarget,
) -> (super::service::Connector, ServiceFixture) {
    let (root, server, owned) =
        serve(ReadFixture::default(), false, None, CLEAN_LAUNCHER_EXIT_CODE).await;
    assert_eq!(owned.client.repository_grants().repositories.len(), 1);
    let fixture = ServiceFixture { root, server };
    let owned = Mutex::new(Some(owned));
    let connector: super::service::Connector = Arc::new(move |owner, _intent| {
        let connection = owned.lock().unwrap().take().expect("one connected fixture");
        let registry = Arc::clone(&registry);
        let destination = destination.clone();
        Box::pin(async move {
            registry
                .prepare_fixture_with_destination(
                    &Handle::current(),
                    &owner,
                    connection,
                    destination,
                )
                .await
        })
    });
    (connector, fixture)
}
pub(super) async fn service_connector_with<H>(
    registry: Arc<RemoteConnections>,
    handlers: Vec<H>,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    launcher_exit: u8,
) -> (super::service::Connector, Vec<ServiceFixture>)
where
    H: ReadHandler<Operation = RepositoryOperation, Output = RepositoryResult>,
{
    let count = handlers.len();
    assert!(count > 0);
    let mut owners = std::collections::VecDeque::new();
    let mut fixtures = Vec::new();
    for handler in handlers {
        let (root, server, owned) = serve(handler, false, None, launcher_exit).await;
        assert_eq!(owned.client.repository_grants().repositories.len(), 1);
        owners.push_back(owned);
        fixtures.push(ServiceFixture { root, server });
    }
    assert_eq!(fixtures.len(), count);
    let owners = Mutex::new(owners);
    let connector: super::service::Connector = Arc::new(move |owner, _intent| {
        let owned = owners.lock().unwrap().pop_front().unwrap();
        let registry = Arc::clone(&registry);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        Box::pin(async move {
            entered.notify_one();
            tokio::time::timeout(WAIT, release.notified()).await.unwrap();
            registry.prepare_fixture(&Handle::current(), &owner, owned).await
        })
    });
    (connector, fixtures)
}

fn connect_error_variant(error: &ConnectError) -> &'static str {
    match error {
        ConnectError::InvalidIntent { .. } => "InvalidIntent",
        ConnectError::InputTooLarge => "InputTooLarge",
        ConnectError::UnsupportedHost => "UnsupportedHost",
        ConnectError::AppArmorProfileUnavailable { .. } => "AppArmorProfileUnavailable",
        ConnectError::ResourceDirectoryUnavailable { .. } => "ResourceDirectoryUnavailable",
        ConnectError::ResourceStagingFailed { .. } => "ResourceStagingFailed",
        ConnectError::ConsentMissing => "ConsentMissing",
        ConnectError::ConsentArtifactUnapproved => "ConsentArtifactUnapproved",
        ConnectError::ConsentUnreadable => "ConsentUnreadable",
        ConnectError::ResourceBundleUnavailable => "ResourceBundleUnavailable",
        ConnectError::ResourceBundleFailedVerification => "ResourceBundleFailedVerification",
        ConnectError::InvalidSshPort { .. } => "InvalidSshPort",
        ConnectError::Artifact(_) => "Artifact",
        ConnectError::Preparation(_) => "Preparation",
        ConnectError::Tunnel(_) => "Tunnel",
        ConnectError::Protocol(_) => "Protocol",
        ConnectError::VersionMismatch => "VersionMismatch",
        ConnectError::InvalidCatalog => "InvalidCatalog",
        ConnectError::InvalidEvent => "InvalidEvent",
        ConnectError::Io { .. } => "Io",
        ConnectError::Timeout { .. } => "Timeout",
        ConnectError::OutputTooLarge { .. } => "OutputTooLarge",
        ConnectError::Exited { .. } => "Exited",
        ConnectError::LauncherExited => "LauncherExited",
        ConnectError::HostKeyChanged { .. } => "HostKeyChanged",
        ConnectError::HostKeyUnverified { .. } => "HostKeyUnverified",
        ConnectError::AuthenticationRefused { .. } => "AuthenticationRefused",
        ConnectError::HostUnreachable { .. } => "HostUnreachable",
        ConnectError::Cancelled => "Cancelled",
        ConnectError::SupervisorStopped => "SupervisorStopped",
        ConnectError::CleanupRetentionLimitReached => "CleanupRetentionLimitReached",
        ConnectError::CleanupFailed { .. } => "CleanupFailed",
        ConnectError::StagingCleanup { .. } => "StagingCleanup",
        ConnectError::Diagnosed { .. } => "Diagnosed",
    }
}

#[test]
fn ipc_error_maps_every_connect_error_variant_to_a_code_and_a_structured_payload() {
    use shared_errors::{DaemonArtifactError, DaemonBootstrapError, SshTunnelError};
    use shared_types::remote_connect::RemoteConnectFailureCode as FailureCode;
    let cases: Vec<(ConnectError, IpcErrorCode, FailureCode)> = vec![
        (
            ConnectError::InvalidIntent { field: "artifacts" },
            IpcErrorCode::RemoteConnect,
            FailureCode::InvalidIntent,
        ),
        (ConnectError::InputTooLarge, IpcErrorCode::RemoteConnect, FailureCode::InputTooLarge),
        (ConnectError::UnsupportedHost, IpcErrorCode::RemoteConnect, FailureCode::UnsupportedHost),
        (
            ConnectError::AppArmorProfileUnavailable { profile: "gitvane" },
            IpcErrorCode::RemoteConnect,
            FailureCode::AppArmorProfileUnavailable,
        ),
        (
            ConnectError::ResourceDirectoryUnavailable { path: PACKAGED_RESOURCE_DIRECTORY },
            IpcErrorCode::RemoteConnect,
            FailureCode::ResourceDirectoryUnavailable,
        ),
        (
            ConnectError::ResourceStagingFailed {
                host: STAGING_HOST.to_owned(),
                phase: shared_errors::RemoteConnectPhase::Upload,
                source: std::sync::Arc::new(ConnectError::ResourceBundleUnavailable),
            },
            IpcErrorCode::RemoteConnect,
            FailureCode::ResourceBundleUnavailable,
        ),
        (ConnectError::ConsentMissing, IpcErrorCode::RemoteConnect, FailureCode::ConsentMissing),
        (
            ConnectError::ConsentMissing.diagnosed(shared_errors::RemoteConnectDiagnostics {
                host: OUT_OF_SCOPE_HOST.to_owned(),
                elapsed: WAIT,
                budget: None,
            }),
            IpcErrorCode::RemoteConnect,
            FailureCode::ConsentMissing,
        ),
        (
            ConnectError::ConsentArtifactUnapproved,
            IpcErrorCode::RemoteConnect,
            FailureCode::ConsentArtifactUnapproved,
        ),
        (
            ConnectError::ConsentUnreadable,
            IpcErrorCode::RemoteConnect,
            FailureCode::ConsentUnreadable,
        ),
        (
            ConnectError::ResourceBundleUnavailable,
            IpcErrorCode::RemoteConnect,
            FailureCode::ResourceBundleUnavailable,
        ),
        (
            ConnectError::ResourceBundleFailedVerification,
            IpcErrorCode::RemoteConnect,
            FailureCode::ResourceBundleFailedVerification,
        ),
        (
            ConnectError::InvalidSshPort { source: "not-a-port".parse::<u16>().unwrap_err() },
            IpcErrorCode::RemoteConnect,
            FailureCode::InvalidSshPort,
        ),
        (
            ConnectError::Artifact(DaemonArtifactError::DigestMismatch),
            IpcErrorCode::RemoteConnect,
            FailureCode::ArtifactRejected,
        ),
        (
            ConnectError::Preparation(DaemonBootstrapError::UnsafeResource),
            IpcErrorCode::RemoteConnect,
            FailureCode::PreparationFailed,
        ),
        (
            ConnectError::Tunnel(SshTunnelError::NoRuntime),
            IpcErrorCode::RemoteConnect,
            FailureCode::TunnelFailed,
        ),
        (
            ConnectError::Protocol(Error::RemoteTransport { reason: "fixture refusal" }),
            IpcErrorCode::Transport,
            FailureCode::ProtocolFailed,
        ),
        (
            ConnectError::Protocol(Error::RemoteProtocolVersionMismatch {
                server_version: REMOTE_PROTOCOL_VERSION,
                client_version: REMOTE_PROTOCOL_VERSION - 1,
            }),
            IpcErrorCode::RemoteProtocolVersionMismatch,
            FailureCode::ProtocolVersionMismatch,
        ),
        (
            ConnectError::Protocol(Error::RemoteDaemonArtifactUnavailable {
                search: Default::default(),
            }),
            IpcErrorCode::RemoteDaemonArtifactUnavailable,
            FailureCode::ArtifactUnavailable,
        ),
        (
            ConnectError::Protocol(Error::Validation { reason: "fixture".to_owned() }),
            IpcErrorCode::Validation,
            FailureCode::ProtocolFailed,
        ),
        (
            ConnectError::Protocol(Error::OwnedRemoteDataBusy),
            IpcErrorCode::Busy,
            FailureCode::ProtocolFailed,
        ),
        (ConnectError::VersionMismatch, IpcErrorCode::RemoteConnect, FailureCode::VersionMismatch),
        (ConnectError::InvalidCatalog, IpcErrorCode::RemoteConnect, FailureCode::InvalidCatalog),
        (ConnectError::InvalidEvent, IpcErrorCode::RemoteConnect, FailureCode::InvalidEvent),
        (
            ConnectError::Io {
                phase: RemoteConnectPhase::Launch,
                operation: "fixture_operation",
                source: std::io::Error::other("fixture"),
            },
            IpcErrorCode::RemoteConnect,
            FailureCode::IoFailed,
        ),
        (
            ConnectError::Timeout {
                phase: RemoteConnectPhase::Authentication,
                budget: TIMEOUT_BUDGET,
            },
            IpcErrorCode::RemoteConnect,
            FailureCode::TimedOut,
        ),
        (
            ConnectError::OutputTooLarge { phase: RemoteConnectPhase::Upload },
            IpcErrorCode::RemoteConnect,
            FailureCode::OutputTooLarge,
        ),
        (
            ConnectError::Exited { phase: RemoteConnectPhase::Launch, code: Some(125) },
            IpcErrorCode::RemoteConnect,
            FailureCode::ProcessExited,
        ),
        (ConnectError::LauncherExited, IpcErrorCode::RemoteConnect, FailureCode::ProcessExited),
        (
            ConnectError::HostKeyChanged { phase: RemoteConnectPhase::Upload },
            IpcErrorCode::RemoteConnect,
            FailureCode::HostKeyChanged,
        ),
        (
            ConnectError::HostKeyUnverified { phase: RemoteConnectPhase::Capability },
            IpcErrorCode::RemoteConnect,
            FailureCode::HostKeyUnverified,
        ),
        (
            ConnectError::AuthenticationRefused { phase: RemoteConnectPhase::Launch },
            IpcErrorCode::RemoteConnect,
            FailureCode::AuthenticationRefused,
        ),
        (
            ConnectError::HostUnreachable { phase: RemoteConnectPhase::Upload },
            IpcErrorCode::RemoteConnect,
            FailureCode::HostUnreachable,
        ),
        (ConnectError::Cancelled, IpcErrorCode::RemoteConnect, FailureCode::Cancelled),
        (
            ConnectError::SupervisorStopped,
            IpcErrorCode::RemoteConnect,
            FailureCode::SupervisorStopped,
        ),
        (
            ConnectError::CleanupRetentionLimitReached,
            IpcErrorCode::RemoteConnect,
            FailureCode::CleanupRetentionLimitReached,
        ),
        (
            ConnectError::CleanupFailed {
                primary: Box::new(ConnectError::Cancelled),
                cleanup: Box::new(ConnectError::SupervisorStopped),
            },
            IpcErrorCode::RemoteConnect,
            FailureCode::Cancelled,
        ),
        (
            ConnectError::StagingCleanup {
                path: "/home/fixture/.gitvane-stage-abc".to_owned(),
                source: Box::new(ConnectError::Timeout {
                    phase: RemoteConnectPhase::Shutdown,
                    budget: TIMEOUT_BUDGET,
                }),
            },
            IpcErrorCode::RemoteConnect,
            FailureCode::TimedOut,
        ),
    ];
    let source =
        syn::parse_file(include_str!("../../../crates/shared-errors/src/remote_connect.rs"))
            .expect("valid remote connection error source");
    let declared: std::collections::BTreeSet<String> = source
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "RemoteConnectError" => {
                Some(item.variants.iter().map(|variant| variant.ident.to_string()).collect())
            }
            _ => None,
        })
        .expect("RemoteConnectError is declared");
    assert!(declared.len() >= MIN_CONNECT_ERROR_VARIANTS);
    let covered: std::collections::BTreeSet<String> =
        cases.iter().map(|(error, _, _)| connect_error_variant(error).to_owned()).collect();
    assert_eq!(covered, declared);
    assert!(cases.len() > covered.len());
    for (error, expected_code, expected_failure) in cases {
        let variant = connect_error_variant(&error);
        let mapped = ipc_error(error);
        assert_eq!(mapped.code, expected_code, "{variant}");
        if expected_failure == FailureCode::ResourceDirectoryUnavailable {
            let failure = mapped.remote_connect.as_ref().expect("structured resource refusal");
            assert_eq!(
                failure.phase(),
                Some(shared_types::remote_connect::RemoteConnectFailurePhase::Launch)
            );
            assert!(mapped.message.contains(PACKAGED_RESOURCE_DIRECTORY));
        }
        if variant == "ResourceStagingFailed" {
            let failure = mapped.remote_connect.as_ref().expect("structured staging failure");
            assert!(mapped.message.contains(STAGING_HOST));
            assert_eq!(
                failure.phase(),
                Some(shared_types::remote_connect::RemoteConnectFailurePhase::Upload)
            );
        }
        if expected_failure == FailureCode::ProtocolVersionMismatch {
            let failure = mapped.remote_connect.as_ref().expect("structured version refusal");
            assert_eq!(failure.server_version(), Some(REMOTE_PROTOCOL_VERSION));
            assert_eq!(failure.client_version(), Some(REMOTE_PROTOCOL_VERSION - 1));
        }
        assert_eq!(mapped.remote_connect.map(|failure| failure.code()), Some(expected_failure));
        assert!(!mapped.message.is_empty(), "{variant}");
    }
}

fn fixture_clone_request() -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(FIXTURE_CLONE_URL.to_owned()).unwrap(),
        CloneDestination::try_from(FIXTURE_CLONE_DESTINATION.to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}

fn fixture_clone_job_id() -> RemoteCloneJobId {
    RemoteCloneJobId::try_from(FIXTURE_CLONE_JOB_ID.to_owned()).unwrap()
}

#[tokio::test]
async fn request_host_dispatches_a_host_clone_start_through_the_sessions_host_grant() {
    let (_app_data, registry) = isolated_registry();
    let (owner, _events) = window();
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let welcome = owned.client.welcome().clone();
    let session_id = welcome.session_id.as_str().to_owned();
    let incarnation = welcome.incarnation.as_str().to_owned();
    registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap().commit().unwrap();
    let operation = RepositoryOperation::HostClone(CloneOperation::Start(fixture_clone_request()));
    let response =
        registry.request_host(&owner, &session_id, &incarnation, operation).await.unwrap();
    let RpcResponse::Success(success) = response else { panic!("host clone start required") };
    let RepositoryResult::HostClone(CloneResult::Start(outcome)) = success.result else {
        panic!("clone start outcome required")
    };
    assert_eq!(outcome.job_id.as_str(), FIXTURE_CLONE_JOB_ID);
    assert_eq!(outcome.destination.as_str(), FIXTURE_CLONE_DESTINATION);
    registry.shutdown().await.unwrap();
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn request_host_fences_a_clone_reply_after_session_retirement() {
    let (_app_data, registry) = isolated_arc_registry();
    let (owner, _events) = window();
    let fixture = Fixture::new().await;
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *fixture.handler.0.clone_started.lock().unwrap() = Some(Arc::clone(&started));
    *fixture.handler.0.clone_release.lock().unwrap() = Some(Arc::clone(&release));
    let welcome = fixture.owned.client.welcome().clone();
    let session_id = welcome.session_id.as_str().to_owned();
    let incarnation = welcome.incarnation.as_str().to_owned();
    registry
        .prepare_fixture(&Handle::current(), &owner, fixture.owned)
        .await
        .unwrap()
        .commit()
        .unwrap();
    let request_registry = Arc::clone(&registry);
    let request_owner = owner.clone();
    let request_session_id = session_id.clone();
    let request_incarnation = incarnation.clone();
    let request = tokio::spawn(async move {
        request_registry
            .request_host(
                &request_owner,
                &request_session_id,
                &request_incarnation,
                RepositoryOperation::HostClone(CloneOperation::Start(fixture_clone_request())),
            )
            .await
    });
    started.notified().await;
    let session = registry
        .state
        .lock()
        .unwrap()
        .sessions
        .get(&(session_id.clone(), incarnation.clone()))
        .cloned()
        .unwrap();
    retire_session(&Arc::downgrade(&registry.state), &session, LockPoison::Propagate).unwrap();
    release.notify_one();

    let response = request.await.unwrap();

    assert!(matches!(response, Err(Error::RemotePeerClosed)));
    let retired = registry
        .request_host(
            &owner,
            &session_id,
            &incarnation,
            RepositoryOperation::HostClone(CloneOperation::Start(fixture_clone_request())),
        )
        .await;
    assert!(matches!(retired, Err(Error::RemotePeerClosed)));
    registry.shutdown().await.unwrap();
    await_closed(fixture.root.path(), fixture.server).await;
}

#[tokio::test]
async fn request_host_dispatches_a_host_clone_cancel_through_the_sessions_host_grant() {
    let (_app_data, registry) = isolated_registry();
    let (owner, _events) = window();
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let welcome = owned.client.welcome().clone();
    let session_id = welcome.session_id.as_str().to_owned();
    let incarnation = welcome.incarnation.as_str().to_owned();
    registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap().commit().unwrap();
    let job_id = fixture_clone_job_id();
    let operation = RepositoryOperation::HostClone(CloneOperation::Cancel(job_id.clone()));
    let response =
        registry.request_host(&owner, &session_id, &incarnation, operation).await.unwrap();
    let RpcResponse::Success(success) = response else { panic!("host clone cancel required") };
    let RepositoryResult::HostClone(CloneResult::Cancel(outcome)) = success.result else {
        panic!("clone cancel outcome required")
    };
    assert_eq!(outcome.job_id, job_id);
    assert!(outcome.accepted);
    registry.shutdown().await.unwrap();
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn request_host_rejects_an_unregistered_session_and_incarnation_key() {
    let (_app_data, registry) = isolated_registry();
    let (owner, _events) = window();
    let operation = RepositoryOperation::HostClone(CloneOperation::Cancel(fixture_clone_job_id()));
    let result = registry
        .request_host(&owner, "no-such-session-key", "no-such-incarnation-key", operation)
        .await;
    let Err(error) = result else { panic!("unregistered session key must be refused") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, "remote connection not registered");
}

#[tokio::test]
async fn request_host_rejects_a_window_that_is_not_the_session_owner() {
    let (_app_data, registry) = isolated_registry();
    let (owner, _owner_events) = window();
    let (intruder, _intruder_events) = window();
    let Fixture { root, server, owned, .. } = Fixture::new().await;
    let welcome = owned.client.welcome().clone();
    let session_id = welcome.session_id.as_str().to_owned();
    let incarnation = welcome.incarnation.as_str().to_owned();
    registry.prepare_fixture(&Handle::current(), &owner, owned).await.unwrap().commit().unwrap();
    let operation = RepositoryOperation::HostClone(CloneOperation::Cancel(fixture_clone_job_id()));
    let result = registry.request_host(&intruder, &session_id, &incarnation, operation).await;
    let Err(error) = result else { panic!("foreign window must be refused") };
    let Error::RemoteTransport { reason } = error else {
        panic!("expected RemoteTransport, got {error:?}")
    };
    assert_eq!(reason, "remote connection belongs to another window");
    registry.shutdown().await.unwrap();
    await_closed(root.path(), server).await;
}

#[tokio::test]
async fn cancel_remote_clone_rejects_a_malformed_job_id_with_a_typed_ipc_error() {
    let called = AtomicBool::new(false);
    let result = core::cancel_remote_clone_impl(
        "not a valid remote clone job id".to_owned(),
        |_operation| {
            called.store(true, Ordering::SeqCst);
            async { Err::<RpcResponse<RepositoryResult>, Error>(transport("unexpected request")) }
        },
    )
    .await;
    assert!(!called.load(Ordering::SeqCst));
    let Err(RemoteCloneFailure::Operation(error)) = result else {
        panic!("expected a malformed remote clone job refusal")
    };
    let mapped = IpcError::from(error);
    assert_eq!(mapped.code, IpcErrorCode::RemoteProtocol);
    assert!(!mapped.message.is_empty());
}

#[test]
fn discovery_failure_keeps_the_typed_capability_error_for_the_consent_modal() {
    let error =
        ipc_error(ConnectError::Exited { phase: RemoteConnectPhase::Capability, code: Some(255) });
    assert_eq!(error.code, IpcErrorCode::RemoteConnect);
    let failure = error.remote_connect.expect("discovery failure must remain structured");
    assert_eq!(
        failure.code(),
        shared_types::remote_connect::RemoteConnectFailureCode::ProcessExited
    );
    assert_eq!(
        failure.phase(),
        Some(shared_types::remote_connect::RemoteConnectFailurePhase::Capability)
    );
    assert_eq!(failure.exit_code(), Some(255));
}

#[test]
fn staging_policy_exit_is_preserved_for_consent_copy() {
    let error =
        ipc_error(ConnectError::Exited { phase: RemoteConnectPhase::Capability, code: Some(125) });
    assert_eq!(error.code, IpcErrorCode::RemoteConnect);
    let failure = error.remote_connect.expect("policy failure must remain structured");
    assert_eq!(
        failure.code(),
        shared_types::remote_connect::RemoteConnectFailureCode::ProcessExited
    );
    assert_eq!(
        failure.phase(),
        Some(shared_types::remote_connect::RemoteConnectFailurePhase::Capability)
    );
    assert_eq!(failure.exit_code(), Some(125));
}
