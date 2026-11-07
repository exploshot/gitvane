#![cfg(unix)]

use crate::common;
use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::DaemonReadBinding;
use providers_remote::{
    AuthSecret, Cancellation, InvalidationReceiver, InvalidationSink, PendingInvalidation,
    ReadHandler, RemoteServer, TransportLimits, invalidation_channel,
};
use shared_errors::{Error, Result};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowNode, FlowPackage};
use shared_types::remote_catalog::RepositoryGrants;
use shared_types::remote_events::{InvalidationKind, InvalidationMethod, RepositoryInvalidation};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcRequest, ServerWelcome,
};
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flows::{BUILTIN_FLOW_ID, BUILTIN_FLOW_VERSION};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const TOKEN: [u8; 32] = [73; 32];
const LABEL: &str = "invalidation recovery";
const INSTANCE: &str = "cli-invalidation-recovery";
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
const COMMAND_RETURN_BOUND: Duration = Duration::from_secs(10);
const SATURATION_EVENTS: u64 = 40;
const LEASE_CAPACITY: usize = 1;
const MODIFIED_CONTENT: &str = "modified during remote recovery\n";
const OVERFLOW_DIAGNOSTIC: &str = "remote invalidation discontinuity source=client-queue-overflow";
const SNAPSHOT_REFUSAL: &str = "fixture refuses snapshot recovery";
const RECOVERY_WARNING: &str = "warning: remote invalidation recovery failed";
const RECOVERY_CLOSE_WARNING: &str = "warning: remote recovery connection cleanup failed";
const SNAPSHOT_TIMEOUT: &str = "remote invalidation snapshot timed out";
const FLOW_TITLE: &str = "Remote admission";
const FLOW_BRIEF: &str = "Return the admitted execution before its node finishes";
const FLOW_TARGET_BRANCH: &str = "main";

#[derive(Clone, Copy, PartialEq, Eq)]
enum TestedCommand {
    Status,
    FlowRunStart,
    FlowStart,
}

struct WaitingFlowRunner {
    started: Arc<Notify>,
}

impl FlowNodeRunner for WaitingFlowRunner {
    fn execute<'a>(
        &'a self,
        _: &'a FlowNode,
        _: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            self.started.notify_one();
            progress.cancelled().await;
            Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged })
        })
    }

    fn integrate<'a>(
        &'a self,
        _: &'a FlowExecution,
        _: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Debug)]
struct Admission {
    at: Instant,
    result: RepositoryResult,
}

#[derive(Clone, Copy)]
enum SnapshotBehavior {
    Production,
    Refuse,
    Withhold,
    Disconnect,
}

struct RecoveryHost {
    binding: DaemonReadBinding,
    flow: Option<Arc<FlowService>>,
    overflow: bool,
    invalidations: InvalidationSink,
    receiver: Mutex<Option<InvalidationReceiver>>,
    welcome: Mutex<Option<ServerWelcome>>,
    admitted: Mutex<Option<oneshot::Sender<Admission>>>,
    operations: Arc<Mutex<Vec<RepositoryOperation>>>,
    snapshots: Arc<Mutex<Vec<git_engine::StatusSnapshot>>>,
    published: Arc<AtomicUsize>,
    snapshot_behavior: SnapshotBehavior,
    disconnect: Mutex<Option<oneshot::Sender<()>>>,
}

impl RecoveryHost {
    async fn saturate_invalidations(&self, grant: RemoteGrantId) -> Result<()> {
        let welcome = self.welcome.lock().expect("welcome lock").clone().expect("welcome");
        for sequence in 1..=SATURATION_EVENTS {
            let (validated, consumed) = oneshot::channel();
            let published = Arc::clone(&self.published);
            self.invalidations.publish(PendingInvalidation::new(
                RepositoryInvalidation {
                    jsonrpc: JsonRpcVersion::V2,
                    protocol_version: REMOTE_PROTOCOL_VERSION,
                    method: InvalidationMethod::RepositoryInvalidated,
                    session_id: welcome.session_id.clone(),
                    incarnation: welcome.incarnation.clone(),
                    grant_id: grant.clone(),
                    epoch: RequestId::new(1)?,
                    sequence: RequestId::new(sequence)?,
                    generation: RequestId::new(sequence)?,
                    kind: InvalidationKind::Changed,
                    head_oid: None,
                    updated_refs: Vec::new(),
                    dirty_worktrees: vec![grant.clone()],
                    timestamp: RequestId::new(sequence)?,
                },
                async move {
                    published.fetch_add(1, Ordering::SeqCst);
                    validated.send(()).expect("invalidation observer");
                    Ok(())
                },
                || Ok(()),
            )?)?;
            timeout(COMMAND_RETURN_BOUND, consumed)
                .await
                .expect("invalidation publication deadline")
                .expect("invalidation validated");
        }
        Ok(())
    }
}

impl ReadHandler for RecoveryHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()> {
        self.binding.session_opened(welcome)?;
        *self.welcome.lock().expect("welcome lock") = Some(welcome.clone());
        Ok(())
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        self.binding.repository_grants(welcome)
    }

    fn take_invalidations(&self, _: &ServerWelcome) -> Result<Option<InvalidationReceiver>> {
        Ok(self.receiver.lock().expect("receiver lock").take())
    }

    fn response_delivered(
        &self,
        session: &RemoteSessionId,
        id: RequestId,
        delivered: bool,
    ) -> Result<()> {
        self.binding.response_delivered(session, id, delivered)
    }

    fn session_closed(&self, session: &RemoteSessionId) {
        self.binding.session_closed(session);
    }

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        self.binding.resolve_grant(request)
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        self.binding.matches_result(operation, result)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> Result<Self::Output> {
        let admitted_command = matches!(
            &request.params,
            RepositoryOperation::Read(ReadOperation::Status {})
                | RepositoryOperation::Flow(FlowOperation::Start { .. })
        );
        let grant = request.grant_id.clone();
        self.operations.lock().expect("operations lock").push(request.params.clone());
        if matches!(
            &request.params,
            RepositoryOperation::Read(ReadOperation::StatusSnapshot { .. })
        ) {
            match self.snapshot_behavior {
                SnapshotBehavior::Production => {}
                SnapshotBehavior::Refuse => {
                    return Err(Error::Validation { reason: SNAPSHOT_REFUSAL.to_owned() });
                }
                SnapshotBehavior::Withhold => {
                    cancellation.cancelled().await;
                    return Err(Error::RemotePeerClosed);
                }
                SnapshotBehavior::Disconnect => {
                    self.disconnect
                        .lock()
                        .expect("disconnect lock")
                        .take()
                        .expect("one disconnect")
                        .send(())
                        .expect("disconnect observer");
                    cancellation.cancelled().await;
                    return Err(Error::RemotePeerClosed);
                }
            }
        }
        let result = match &request.params {
            RepositoryOperation::Flow(FlowOperation::Start {
                flow_id,
                version,
                package,
                definition,
            }) => {
                let execution = self
                    .flow
                    .as_ref()
                    .expect("flow service")
                    .start_remote(flow_id.clone(), *version, package.clone(), definition.clone())
                    .await?;
                RepositoryResult::Flow(FlowResult::Execution(execution))
            }
            RepositoryOperation::Flow(FlowOperation::Get { id }) => {
                let execution = self.flow.as_ref().expect("flow service").get(id.clone()).await?;
                RepositoryResult::Flow(FlowResult::Execution(execution))
            }
            _ => self.binding.execute(request, cancellation).await?,
        };
        if let RepositoryResult::Read(ReadResult::StatusSnapshot(snapshot)) = &result {
            self.snapshots.lock().expect("snapshots lock").push(snapshot.clone());
        }
        if admitted_command {
            self.admitted
                .lock()
                .expect("admission lock")
                .take()
                .expect("one command admission")
                .send(Admission { at: Instant::now(), result: result.clone() })
                .expect("admission observer");
            if self.overflow {
                self.saturate_invalidations(grant).await?;
            }
        }
        Ok(result)
    }
}

struct Serving(JoinHandle<Result<()>>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn status_with_overflow(snapshot_behavior: SnapshotBehavior) -> String {
    command_with_invalidations(TestedCommand::Status, true, snapshot_behavior).await
}

async fn command_with_invalidations(
    command: TestedCommand,
    overflow: bool,
    snapshot_behavior: SnapshotBehavior,
) -> String {
    let fixture = common::repository();
    std::fs::write(fixture.path.join(common::TRACKED), MODIFIED_CONTENT).expect("modify fixture");
    let runtime = tempfile::tempdir().expect("runtime");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), TOKEN).expect("token");
    let client_data = tempfile::tempdir().expect("client data");
    let daemon_data = tempfile::tempdir().expect("daemon data");
    let flow_store = match command {
        TestedCommand::Status => None,
        TestedCommand::FlowRunStart | TestedCommand::FlowStart => Some(Arc::new(
            store::open_app_sql_store(daemon_data.path()).expect("daemon flow store"),
        )),
    };
    let started = Arc::new(Notify::new());
    let flow = flow_store.as_ref().map(|store| {
        Arc::new(FlowService::new(
            Arc::clone(store),
            Arc::new(WaitingFlowRunner { started: Arc::clone(&started) }),
        ))
    });
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.path).expect("repository identity"),
            &fixture.path,
            GrantSource::HostConfiguration,
        )
        .expect("repository grant");
    let admission = Arc::new(scope.admit(&fixture.path).expect("repository admission"));
    let binding = DaemonReadBinding::with_repositories(
        scope,
        GitScheduler::new(Default::default()).expect("scheduler"),
        ReadServices::default(),
        Arc::new(
            LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("leases"),
        ),
        vec![(ProtocolText::try_from(LABEL.to_owned()).expect("label"), admission)],
    )
    .expect("binding");
    let (invalidations, receiver) = invalidation_channel();
    let (admitted, admission) = oneshot::channel();
    let operations = Arc::new(Mutex::new(Vec::new()));
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let published = Arc::new(AtomicUsize::new(0));
    let (disconnect, disconnected) = oneshot::channel();
    let server = RemoteServer::new(
        RecoveryHost {
            binding,
            flow: flow.clone(),
            overflow,
            invalidations,
            receiver: Mutex::new(Some(receiver)),
            welcome: Mutex::new(None),
            admitted: Mutex::new(Some(admitted)),
            operations: Arc::clone(&operations),
            snapshots: Arc::clone(&snapshots),
            published: Arc::clone(&published),
            snapshot_behavior,
            disconnect: Mutex::new(Some(disconnect)),
        },
        AuthSecret::from_bytes(TOKEN),
        RemoteIncarnationId::try_from(INSTANCE.to_owned()).expect("incarnation"),
        ProtocolText::try_from(INSTANCE.to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).expect("listener");
    let mut serving = Serving(tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("client connection");
        tokio::select! {
            result = server.serve_private_stream(stream) => result,
            result = disconnected => {
                result.expect("snapshot disconnect");
                Ok(())
            }
        }
    }));
    let mut process = Command::new(env!("CARGO_BIN_EXE_gv"));
    process
        .arg("--remote")
        .arg(runtime.path())
        .args(["--grant", LABEL, "--json"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, client_data.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match command {
        TestedCommand::Status => {
            process.arg("status");
        }
        TestedCommand::FlowRunStart | TestedCommand::FlowStart => {
            let package = serde_json::to_string(&FlowPackage {
                repository_path: fixture.path.to_str().expect("repository path").to_owned(),
                title: FLOW_TITLE.to_owned(),
                brief: FLOW_BRIEF.to_owned(),
                target_branch: FLOW_TARGET_BRANCH.to_owned(),
                plan: None,
                multiplan_approval: None,
            })
            .expect("flow package");
            process.arg("flow");
            if command == TestedCommand::FlowRunStart {
                process.arg("run");
            }
            process
                .args(["start", BUILTIN_FLOW_ID, "--version"])
                .arg(BUILTIN_FLOW_VERSION.to_string())
                .args(["--package", &package]);
        }
    }
    let child = process.spawn().expect("gv process");
    let admission = timeout(COMMAND_RETURN_BOUND, admission)
        .await
        .expect("command admission deadline")
        .expect("command admitted");
    let output = timeout_at(admission.at + COMMAND_RETURN_BOUND, child.wait_with_output())
        .await
        .expect("gv exits within ten seconds of admission")
        .expect("gv output");
    assert!(admission.at.elapsed() < COMMAND_RETURN_BOUND);
    timeout(COMMAND_RETURN_BOUND, &mut serving.0)
        .await
        .expect("server shutdown deadline")
        .expect("server joined")
        .expect("server closed");
    assert_eq!(
        output.status.code(),
        Some(i32::from(gitvane_cli::reply::EXIT_SUCCESS)),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("command JSON");
    match command {
        TestedCommand::Status => {
            common::assert_success(&reply, "status", "status");
            let entries = reply["result"]["data"]["entries"].as_array().expect("status entries");
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["path"], common::TRACKED);
        }
        TestedCommand::FlowRunStart | TestedCommand::FlowStart => {
            let RepositoryResult::Flow(FlowResult::Execution(execution)) = &admission.result else {
                panic!("admitted flow result");
            };
            shared_types::agent_runtime::AgentRunId::try_from(execution.id.clone())
                .expect("generated execution id");
            assert_eq!(reply["status"], "success");
            assert_eq!(reply["command"], "flow.run.start");
            assert!(!execution.nodes.is_empty());
            assert_eq!(reply["result"], serde_json::to_value(execution).expect("admitted flow"));
            assert_eq!(execution.state, FlowExecutionState::Running);
            timeout(COMMAND_RETURN_BOUND, started.notified()).await.expect("flow node started");
            let service = flow.as_ref().expect("flow service");
            let persisted = service.get(execution.id.clone()).await.expect("persisted flow");
            assert_eq!(persisted.state, FlowExecutionState::Running);
            assert_eq!(persisted.id, execution.id);
            let executions = service.list(BUILTIN_FLOW_ID.to_owned()).await.expect("daemon flows");
            assert_eq!(executions.len(), 1);
            assert_eq!(executions[0].id, execution.id);
            let client_store =
                store::open_peer_sql_store(client_data.path()).expect("client store");
            let definitions = client_store.list_flows().await.expect("client flow definitions");
            assert!(!definitions.is_empty());
            assert!(
                client_store
                    .list_flow_executions(BUILTIN_FLOW_ID.to_owned())
                    .await
                    .expect("client executions")
                    .is_empty()
            );
            client_store.close().await.expect("close client flow store");
            let stopped =
                timeout(COMMAND_RETURN_BOUND, service.stop(persisted.id, persisted.revision))
                    .await
                    .expect("flow cleanup deadline")
                    .expect("stop flow");
            assert_eq!(stopped.state, FlowExecutionState::Stopped);
            flow_store
                .as_ref()
                .expect("daemon flow store")
                .close()
                .await
                .expect("close daemon store");
        }
    }
    {
        let operations = operations.lock().expect("observed operations");
        assert_eq!(operations.len(), if overflow { 2 } else { 1 });
        match command {
            TestedCommand::Status => {
                assert!(matches!(
                    &operations[0],
                    RepositoryOperation::Read(ReadOperation::Status {})
                ));
            }
            TestedCommand::FlowRunStart | TestedCommand::FlowStart => {
                assert!(matches!(
                    &operations[0],
                    RepositoryOperation::Flow(FlowOperation::Start { .. })
                ));
            }
        }
        let snapshots = snapshots.lock().expect("observed snapshots");
        if overflow {
            assert_eq!(published.load(Ordering::SeqCst), SATURATION_EVENTS as usize);
            assert!(matches!(
                &operations[1],
                RepositoryOperation::Read(ReadOperation::StatusSnapshot { paths }) if paths.is_empty()
            ));
            match snapshot_behavior {
                SnapshotBehavior::Production => {
                    assert_eq!(snapshots.len(), 1);
                    assert_eq!(snapshots[0].status.entries.len(), 1);
                    assert_eq!(snapshots[0].status.entries[0].path, common::TRACKED);
                }
                SnapshotBehavior::Refuse
                | SnapshotBehavior::Withhold
                | SnapshotBehavior::Disconnect => {
                    assert!(snapshots.is_empty());
                }
            }
        } else {
            assert_eq!(published.load(Ordering::SeqCst), 0);
            assert!(snapshots.is_empty());
        }
    }
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostics");
    assert_eq!(stderr.matches(OVERFLOW_DIAGNOSTIC).count(), usize::from(overflow), "{stderr}");
    stderr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_status_overflow_recovers_one_production_snapshot_and_exits_with_json() {
    let stderr = status_with_overflow(SnapshotBehavior::Production).await;
    assert!(!stderr.contains(RECOVERY_WARNING), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_status_snapshot_refusal_preserves_original_json_and_exits_within_ten_seconds() {
    let stderr = status_with_overflow(SnapshotBehavior::Refuse).await;
    assert_eq!(stderr.matches(RECOVERY_WARNING).count(), 1, "{stderr}");
    assert!(stderr.contains(SNAPSHOT_REFUSAL), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_status_snapshot_timeout_preserves_original_json_and_exits_within_ten_seconds() {
    let stderr = status_with_overflow(SnapshotBehavior::Withhold).await;
    assert_eq!(stderr.matches(RECOVERY_WARNING).count(), 1, "{stderr}");
    assert!(stderr.contains(SNAPSHOT_TIMEOUT), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_status_snapshot_disconnect_preserves_original_json_and_exits_within_ten_seconds() {
    let stderr = status_with_overflow(SnapshotBehavior::Disconnect).await;
    assert_eq!(stderr.matches(RECOVERY_WARNING).count(), 1, "{stderr}");
    assert_eq!(stderr.matches(RECOVERY_CLOSE_WARNING).count(), 1, "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_returns_running_admission_without_polling() {
    let stderr = command_with_invalidations(
        TestedCommand::FlowRunStart,
        false,
        SnapshotBehavior::Production,
    )
    .await;
    assert!(!stderr.contains(RECOVERY_WARNING), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_overflow_recovers_once_and_returns_running_admission() {
    let stderr =
        command_with_invalidations(TestedCommand::FlowRunStart, true, SnapshotBehavior::Production)
            .await;
    assert!(!stderr.contains(RECOVERY_WARNING), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_alias_overflow_returns_running_admission() {
    let stderr =
        command_with_invalidations(TestedCommand::FlowStart, true, SnapshotBehavior::Production)
            .await;
    assert!(!stderr.contains(RECOVERY_WARNING), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_snapshot_refusal_preserves_admission() {
    let stderr =
        command_with_invalidations(TestedCommand::FlowRunStart, true, SnapshotBehavior::Refuse)
            .await;
    assert_eq!(stderr.matches(RECOVERY_WARNING).count(), 1, "{stderr}");
    assert!(stderr.contains(SNAPSHOT_REFUSAL), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_snapshot_timeout_preserves_admission() {
    let stderr =
        command_with_invalidations(TestedCommand::FlowRunStart, true, SnapshotBehavior::Withhold)
            .await;
    assert_eq!(stderr.matches(RECOVERY_WARNING).count(), 1, "{stderr}");
    assert!(stderr.contains(SNAPSHOT_TIMEOUT), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_flow_start_snapshot_disconnect_preserves_admission() {
    let stderr =
        command_with_invalidations(TestedCommand::FlowRunStart, true, SnapshotBehavior::Disconnect)
            .await;
    assert_eq!(stderr.matches(RECOVERY_WARNING).count(), 1, "{stderr}");
    assert_eq!(stderr.matches(RECOVERY_CLOSE_WARNING).count(), 1, "{stderr}");
}
