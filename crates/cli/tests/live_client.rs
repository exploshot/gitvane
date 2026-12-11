use crate::common::assert_failure;
use gitvane_cli::reply::{EXIT_TRANSPORT, EXIT_UNAVAILABLE};
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::remote_leases::RemoteLeaseId;
use shared_types::remote_protocol::{
    ProtocolText, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId, RpcRequest,
    ServerWelcome,
};
use shared_types::remote_workers::{
    WorkerOutcome, WorkerOutputFrame, WorkerOutputText, WorkerOutputUpdate, WorkerStream,
};
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::Notify;
use workspace_runtime::live_control::{
    LiveOperation, LiveResult, LiveWorkerProfile, WorkerOutputPage, WorkerStarted,
};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const TOKEN_BYTES: usize = 32;
const TOKEN: [u8; TOKEN_BYTES] = [79; TOKEN_BYTES];
const RUNTIME_MODE: u32 = 0o700;
const SESSION_TIMEOUT: Duration = Duration::from_secs(5);
const INSTANCE: &str = "live-client-drop-instance";
const VERSION: &str = "fixture-version";
const DAEMON_SESSION_CODE: &str = "remote_session_unavailable";
const HOST_CONTROLLER_CODE: &str = "process_state_unavailable";
const TIMEOUT_CODE: &str = "operation_timed_out";
const OUTCOME_UNKNOWN_CODE: &str = "remote_outcome_unknown";
const UNAVAILABLE_CLASS: &str = "unavailable";
const TRANSPORT_CLASS: &str = "transport";
const SUBSCRIPTION_ID: &str = "42";
const INTENT: &str = r#"{"schemaVersion":1,"host":"fixture.example.test","user":null,"port":22,"repository":{"label":"Fixture","path":"/srv/repo"}}"#;
const ARTIFACT_DIRECTORY: &str = "fixture-artifacts";
const SUBSCRIPTION: u64 = 42;
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const PROFILE_LABEL: &str = "Reviewer";
const SESSION: &str = "session-fixture-one";
const GRANT: &str = "grant-fixture-one";
const CHUNK_TEXT: &str = "reviewing";
const UNEXPECTED_OPERATION: &str = "scripted host received an unscripted operation";
const DATA_DIRECTORY: &str = "app-data";
const PROFILE: &str = "reviewer";
const TASK: &str = "task";
const INPUT: &str = "review";

#[derive(Clone, Copy)]
enum DisconnectPoint {
    AfterHello,
    DuringRequest,
}

struct InterruptedHost {
    request_started: Arc<Notify>,
    disconnect: DisconnectPoint,
}

impl ReadHandler for InterruptedHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        match self.disconnect {
            DisconnectPoint::AfterHello => Err(Error::RemotePeerClosed),
            DisconnectPoint::DuringRequest => Ok(()),
        }
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        _: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> Result<Self::Output> {
        self.request_started.notify_one();
        std::future::pending().await
    }
}

fn bind_runtime(directory: &std::path::Path) -> (std::path::PathBuf, UnixListener) {
    let runtime = directory.join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(RUNTIME_MODE)).unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    (runtime, listener)
}

fn fixture_server<H>(handler: H) -> RemoteServer<H>
where
    H: ReadHandler<Operation = RepositoryOperation, Output = RepositoryResult>,
{
    RemoteServer::new(
        handler,
        AuthSecret::from_bytes(TOKEN),
        RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
        ProtocolText::try_from(VERSION.to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap()
}

async fn gv_against(
    runtime: std::path::PathBuf,
    data_dir: std::path::PathBuf,
    arguments: Vec<String>,
) -> std::process::Output {
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--daemon")
            .arg(runtime)
            .arg("--json")
            .args(arguments)
            .env("GITVANE_DATA_DIR", data_dir)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

async fn interrupted_live_request(
    command: &[&str],
    disconnect: DisconnectPoint,
    expected_exit: u8,
) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, listener) = bind_runtime(directory.path());
    let request_started = Arc::new(Notify::new());
    let server = fixture_server(InterruptedHost {
        request_started: Arc::clone(&request_started),
        disconnect,
    });
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        server.serve_private_stream(stream).await
    });
    let arguments = command.iter().map(|argument| (*argument).to_owned()).collect::<Vec<_>>();
    let process =
        tokio::spawn(gv_against(runtime, directory.path().join(DATA_DIRECTORY), arguments));
    match disconnect {
        DisconnectPoint::AfterHello => {
            let result = tokio::time::timeout(SESSION_TIMEOUT, serving).await.unwrap().unwrap();
            assert!(matches!(result, Err(Error::RemotePeerClosed)));
        }
        DisconnectPoint::DuringRequest => {
            tokio::time::timeout(SESSION_TIMEOUT, request_started.notified()).await.unwrap();
            serving.abort();
        }
    }
    let output = tokio::time::timeout(SESSION_TIMEOUT, process).await.unwrap().unwrap();
    assert_eq!(output.status.code(), Some(i32::from(expected_exit)));
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_daemon_drop_after_hello_reports_remote_session_unavailable() {
    let reply = interrupted_live_request(
        &["remote", "worker", "logs", "--subscription", SUBSCRIPTION_ID],
        DisconnectPoint::AfterHello,
        EXIT_UNAVAILABLE,
    )
    .await;
    assert_failure(&reply, DAEMON_SESSION_CODE, UNAVAILABLE_CLASS);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_host_controller_drop_after_hello_reports_process_state_unavailable() {
    let reply = interrupted_live_request(
        &["layer", "status"],
        DisconnectPoint::AfterHello,
        EXIT_UNAVAILABLE,
    )
    .await;
    assert_failure(&reply, HOST_CONTROLLER_CODE, UNAVAILABLE_CLASS);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_daemon_read_dropped_before_reply_reports_remote_session_unavailable() {
    let reply = interrupted_live_request(
        &["remote", "worker", "logs", "--subscription", SUBSCRIPTION_ID],
        DisconnectPoint::DuringRequest,
        EXIT_UNAVAILABLE,
    )
    .await;
    assert_failure(&reply, DAEMON_SESSION_CODE, UNAVAILABLE_CLASS);
}

#[tokio::test(flavor = "multi_thread")]
async fn host_controller_read_dropped_before_reply_reports_process_state_unavailable() {
    let reply = interrupted_live_request(
        &["layer", "status"],
        DisconnectPoint::DuringRequest,
        EXIT_UNAVAILABLE,
    )
    .await;
    assert_failure(&reply, HOST_CONTROLLER_CODE, UNAVAILABLE_CLASS);
}

#[tokio::test(flavor = "multi_thread")]
async fn mutating_live_request_dropped_before_reply_reports_outcome_unknown() {
    let reply = interrupted_live_request(
        &[
            "remote",
            "worker",
            "launch",
            "--intent",
            INTENT,
            "--artifact-dir",
            ARTIFACT_DIRECTORY,
            "--profile-id",
            PROFILE,
            "--task-id",
            TASK,
            "--input",
            INPUT,
        ],
        DisconnectPoint::DuringRequest,
        EXIT_TRANSPORT,
    )
    .await;
    assert_failure(&reply, OUTCOME_UNKNOWN_CODE, TRANSPORT_CLASS);
}

struct ScriptedWorkerHost {
    pages: Arc<Mutex<VecDeque<WorkerOutputPage>>>,
    acknowledged: Arc<Mutex<Vec<u64>>>,
    idle_when_drained: bool,
}

impl ScriptedWorkerHost {
    fn unscripted() -> Error {
        Error::Validation { reason: UNEXPECTED_OPERATION.to_owned() }
    }
}

impl ReadHandler for ScriptedWorkerHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> Result<Self::Output> {
        let RepositoryOperation::LiveControl(operation) = request.params else {
            return Err(Self::unscripted());
        };
        let result = match operation {
            LiveOperation::WorkerProfiles { .. } => {
                LiveResult::WorkerProfiles(vec![LiveWorkerProfile {
                    profile_id: PROFILE.to_owned(),
                    label: PROFILE_LABEL.to_owned(),
                }])
            }
            LiveOperation::LaunchWorker { profile_id, task_id, .. } => {
                LiveResult::WorkerStarted(WorkerStarted {
                    profile_id,
                    task_id,
                    lease_id: LEASE.to_owned(),
                    subscription: SUBSCRIPTION,
                })
            }
            LiveOperation::WorkerOutput { subscription } => {
                let page = self.pages.lock().unwrap().pop_front();
                match page {
                    Some(page) => LiveResult::WorkerOutput(page),
                    None if self.idle_when_drained => {
                        LiveResult::WorkerOutput(idle_page(subscription))
                    }
                    None => return Err(Self::unscripted()),
                }
            }
            LiveOperation::WorkerBlocked { .. } => LiveResult::WorkerBlocked(true),
            LiveOperation::AcknowledgeWorkerOutput { subscription, delivered } => {
                self.acknowledged.lock().unwrap().push(delivered);
                LiveResult::WorkerOutputAcknowledged { subscription, delivered }
            }
            _ => return Err(Self::unscripted()),
        };
        Ok(RepositoryResult::LiveControl(result))
    }
}

fn worker_frame(sequence: u64, update: WorkerOutputUpdate) -> WorkerOutputFrame {
    WorkerOutputFrame::new(
        RemoteSessionId::try_from(SESSION.to_owned()).unwrap(),
        RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
        RemoteGrantId::try_from(GRANT.to_owned()).unwrap(),
        RemoteLeaseId::try_from(LEASE.to_owned()).unwrap(),
        RequestId::new(sequence).unwrap(),
        update,
    )
}

fn output_page(delivered: u64, update: WorkerOutputUpdate, complete: bool) -> WorkerOutputPage {
    WorkerOutputPage {
        subscription: SUBSCRIPTION,
        delivered,
        frames: vec![worker_frame(delivered, update)],
        complete,
    }
}

fn idle_page(subscription: u64) -> WorkerOutputPage {
    WorkerOutputPage { subscription, delivered: 0, frames: Vec::new(), complete: false }
}

async fn scripted_worker_run(
    pages: Vec<WorkerOutputPage>,
    idle_when_drained: bool,
    command: &[&str],
) -> (std::process::Output, Vec<u64>, usize) {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, listener) = bind_runtime(directory.path());
    let pages = Arc::new(Mutex::new(VecDeque::from(pages)));
    let acknowledged = Arc::new(Mutex::new(Vec::new()));
    let server = Arc::new(fixture_server(ScriptedWorkerHost {
        pages: Arc::clone(&pages),
        acknowledged: Arc::clone(&acknowledged),
        idle_when_drained,
    }));
    let serving = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let server = Arc::clone(&server);
            tokio::spawn(async move { server.serve_private_stream(stream).await });
        }
    });
    let arguments = command.iter().map(|argument| (*argument).to_owned()).collect::<Vec<_>>();
    let output = tokio::time::timeout(
        SESSION_TIMEOUT,
        gv_against(runtime, directory.path().join(DATA_DIRECTORY), arguments),
    )
    .await
    .unwrap();
    serving.abort();
    let acknowledged = acknowledged.lock().unwrap().clone();
    let undelivered = pages.lock().unwrap().len();
    (output, acknowledged, undelivered)
}

async fn scripted_worker_reply(
    pages: Vec<WorkerOutputPage>,
    command: &[&str],
) -> (Value, Vec<u64>, usize) {
    let (output, acknowledged, undelivered) = scripted_worker_run(pages, false, command).await;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    (serde_json::from_slice(&output.stdout).unwrap(), acknowledged, undelivered)
}

fn connection_arguments<'a>(command: &'a [&'a str]) -> Vec<&'a str> {
    let mut arguments = vec!["remote", "worker"];
    arguments.extend_from_slice(command);
    arguments.extend(["--intent", INTENT, "--artifact-dir", ARTIFACT_DIRECTORY]);
    arguments
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_worker_list_profiles_reports_the_hosts_profiles() {
    let (reply, _, _) =
        scripted_worker_reply(Vec::new(), &connection_arguments(&["list-profiles"])).await;
    let profiles = reply["result"].as_array().unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["profileId"], PROFILE);
    assert_eq!(profiles[0]["label"], PROFILE_LABEL);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_worker_launch_reports_the_subscription_to_follow() {
    let mut command = connection_arguments(&["launch"]);
    command.extend(["--profile-id", PROFILE, "--task-id", TASK, "--input", INPUT]);
    let (reply, _, _) = scripted_worker_reply(Vec::new(), &command).await;
    assert_eq!(reply["result"]["subscription"], SUBSCRIPTION);
    assert_eq!(reply["result"]["profileId"], PROFILE);
    assert_eq!(reply["result"]["taskId"], TASK);
    assert_eq!(reply["result"]["leaseId"], LEASE);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_worker_logs_follow_output_until_the_worker_finishes() {
    let chunk = WorkerOutputUpdate::Chunk {
        stream: WorkerStream::Stdout,
        text: WorkerOutputText::try_from(CHUNK_TEXT.to_owned()).unwrap(),
    };
    let finished = WorkerOutputUpdate::Finished { outcome: WorkerOutcome::Exited { code: 0 } };
    let pages = vec![output_page(1, chunk, false), output_page(2, finished, true)];
    let scripted = pages.len();
    let (reply, acknowledged, undelivered) = scripted_worker_reply(
        pages,
        &["remote", "worker", "logs", "--subscription", SUBSCRIPTION_ID],
    )
    .await;
    assert_eq!(reply["result"]["frames"].as_array().unwrap().len(), scripted);
    assert_eq!(reply["result"]["subscription"], SUBSCRIPTION);
    assert_eq!(acknowledged, vec![1, 2]);
    assert_eq!(undelivered, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_worker_blocked_reports_the_hosts_worktree_state() {
    let (reply, _, _) =
        scripted_worker_reply(Vec::new(), &connection_arguments(&["blocked"])).await;
    assert_eq!(reply["result"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_worker_logs_time_out_when_the_worker_never_finishes() {
    let (output, _, _) = scripted_worker_run(
        Vec::new(),
        true,
        &["remote", "worker", "logs", "--subscription", SUBSCRIPTION_ID, "--timeout-seconds", "0"],
    )
    .await;
    assert_eq!(output.status.code(), Some(i32::from(EXIT_TRANSPORT)));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, TIMEOUT_CODE, TRANSPORT_CLASS);
}
