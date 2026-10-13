use crate::common::assert_failure;
use gitvane_cli::reply::{EXIT_TRANSPORT, EXIT_UNAVAILABLE};
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::remote_protocol::{
    ProtocolText, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RpcRequest, ServerWelcome,
};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::sync::Notify;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const TOKEN_BYTES: usize = 32;
const TOKEN: [u8; TOKEN_BYTES] = [79; TOKEN_BYTES];
const RUNTIME_MODE: u32 = 0o700;
const SESSION_TIMEOUT: Duration = Duration::from_secs(5);
const INSTANCE: &str = "live-client-drop-instance";
const VERSION: &str = "fixture-version";
const DAEMON_SESSION_CODE: &str = "remote_session_unavailable";
const HOST_CONTROLLER_CODE: &str = "process_state_unavailable";
const OUTCOME_UNKNOWN_CODE: &str = "remote_outcome_unknown";
const UNAVAILABLE_CLASS: &str = "unavailable";
const TRANSPORT_CLASS: &str = "transport";
const SUBSCRIPTION_ID: &str = "42";
const DELIVERED_COUNT: &str = "1";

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

async fn interrupted_live_request(
    command: &[&str],
    disconnect: DisconnectPoint,
    expected_exit: u8,
) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let runtime = directory.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(RUNTIME_MODE)).unwrap();
    std::fs::write(runtime.join("token"), TOKEN).unwrap();
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).unwrap();
    let request_started = Arc::new(Notify::new());
    let server = RemoteServer::new(
        InterruptedHost { request_started: Arc::clone(&request_started), disconnect },
        AuthSecret::from_bytes(TOKEN),
        RemoteIncarnationId::try_from(INSTANCE.to_owned()).unwrap(),
        ProtocolText::try_from(VERSION.to_owned()).unwrap(),
        TransportLimits::default(),
    )
    .unwrap();
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        server.serve_private_stream(stream).await
    });
    let arguments = command.iter().map(|argument| (*argument).to_owned()).collect::<Vec<_>>();
    let process = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--daemon")
            .arg(runtime)
            .arg("--json")
            .args(arguments)
            .output()
            .unwrap()
    });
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
        &["remote-host", "output", "--subscription", SUBSCRIPTION_ID],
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
        &["remote-host", "output", "--subscription", SUBSCRIPTION_ID],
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
        &["remote-host", "ack", "--subscription", SUBSCRIPTION_ID, "--delivered", DELIVERED_COUNT],
        DisconnectPoint::DuringRequest,
        EXIT_TRANSPORT,
    )
    .await;
    assert_failure(&reply, OUTCOME_UNKNOWN_CODE, TRANSPORT_CLASS);
}
