#![cfg(unix)]

use crate::common;
use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::DaemonReadBinding;
use providers_remote::{
    AuthSecret, Cancellation, InvalidationReceiver, InvalidationSink, PendingInvalidation,
    ReadHandler, RemoteServer, TransportLimits, invalidation_channel,
};
use shared_errors::{Error, Result};
use shared_types::remote_catalog::RepositoryGrants;
use shared_types::remote_events::{InvalidationKind, InvalidationMethod, RepositoryInvalidation};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcRequest, ServerWelcome,
};
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};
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

#[derive(Clone, Copy)]
enum SnapshotBehavior {
    Production,
    Refuse,
    Withhold,
    Disconnect,
}

struct RecoveryHost {
    binding: DaemonReadBinding,
    invalidations: InvalidationSink,
    receiver: Mutex<Option<InvalidationReceiver>>,
    welcome: Mutex<Option<ServerWelcome>>,
    admitted: Mutex<Option<oneshot::Sender<Instant>>>,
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
        let status_command =
            matches!(&request.params, RepositoryOperation::Read(ReadOperation::Status {}));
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
        let result = self.binding.execute(request, cancellation).await?;
        if let RepositoryResult::Read(ReadResult::StatusSnapshot(snapshot)) = &result {
            self.snapshots.lock().expect("snapshots lock").push(snapshot.clone());
        }
        if status_command {
            self.admitted
                .lock()
                .expect("admission lock")
                .take()
                .expect("one status admission")
                .send(Instant::now())
                .expect("admission observer");
            self.saturate_invalidations(grant).await?;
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
    let fixture = common::repository();
    std::fs::write(fixture.path.join(common::TRACKED), MODIFIED_CONTENT).expect("modify fixture");
    let runtime = tempfile::tempdir().expect("runtime");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), TOKEN).expect("token");
    let client_data = tempfile::tempdir().expect("client data");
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
    let child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime.path())
        .args(["--grant", LABEL, "--json", "status"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, client_data.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("gv status process");
    let admitted_at = timeout(COMMAND_RETURN_BOUND, admission)
        .await
        .expect("status admission deadline")
        .expect("status admitted");
    let output = timeout_at(admitted_at + COMMAND_RETURN_BOUND, child.wait_with_output())
        .await
        .expect("gv exits within ten seconds of admission")
        .expect("gv status output");
    assert!(admitted_at.elapsed() < COMMAND_RETURN_BOUND);
    timeout(COMMAND_RETURN_BOUND, &mut serving.0)
        .await
        .expect("server shutdown deadline")
        .expect("server joined")
        .expect("server closed");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("status JSON");
    common::assert_success(&reply, "status", "status");
    let entries = reply["result"]["data"]["entries"].as_array().expect("status entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["path"], common::TRACKED);
    assert_eq!(published.load(Ordering::SeqCst), SATURATION_EVENTS as usize);
    let operations = operations.lock().expect("observed operations");
    assert_eq!(operations.len(), 2);
    assert!(matches!(&operations[0], RepositoryOperation::Read(ReadOperation::Status {})));
    assert!(matches!(
        &operations[1],
        RepositoryOperation::Read(ReadOperation::StatusSnapshot { paths }) if paths.is_empty()
    ));
    let snapshots = snapshots.lock().expect("observed snapshots");
    match snapshot_behavior {
        SnapshotBehavior::Production => {
            assert_eq!(snapshots.len(), 1);
            assert_eq!(snapshots[0].status.entries.len(), entries.len());
            assert_eq!(snapshots[0].status.entries[0].path, common::TRACKED);
        }
        SnapshotBehavior::Refuse | SnapshotBehavior::Withhold | SnapshotBehavior::Disconnect => {
            assert_eq!(snapshots.len(), 0);
        }
    }
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostics");
    assert_eq!(stderr.matches(OVERFLOW_DIAGNOSTIC).count(), 1, "{stderr}");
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
