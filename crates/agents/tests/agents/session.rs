use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc};

use agents::conflict_delivery::{
    ConflictBundleFile, STAGED_CONFLICT_BUNDLE_FILE_PREFIX, STAGED_CONFLICT_BUNDLE_PATH_ENV,
    conflict_bundle_scratch_bytes, describe_conflict_bundle, guest_stdin_bytes,
};
use agents::guest_mcp::{
    GuestMcpRun, GuestMcpVm, effective_configuration_digest, prepare_guest_servers,
};
use agents::microvm::backend::{
    BackendDriver, BackendHandle, CONSOLE_TAIL_BYTES, ConsoleTail, GuestExitFuture, GuestLayerDisk,
    ShareBinding, VmStream,
};
#[cfg(target_os = "linux")]
use agents::microvm::linux::SESSION_DIRECTORY_ID_BYTES;
use agents::microvm::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use agents::microvm::protocol::{
    GuestChannel, GuestFrame, GuestHandshake, HOST_NONCE_BYTES, MountIdentity, MountReport,
    PROTOCOL_VERSION, SHARE_FILESYSTEM, SHARE_MOUNT_POINT, SHARE_TAG, StdioChannel,
};
use agents::microvm::session::{
    GatewayEgressBody, GatewayEgressDecision, GatewayEgressOutcome, GatewayEgressRequest,
    GatewayEgressResponse, GatewayEgressVerdict, GatewayFuture, GuestTransport, McpHostChannel,
    MicroVmRunner, MicroVmSession, MicroVmWorkerBackend, NativeSessionBackend, ResourceLimits,
    SelectedCliProfile, SessionArtifactFiles, SessionArtifacts, SessionBackend, SessionCapacity,
    SessionClock, SessionFuture, SessionGateway, SessionRecords, SessionServices, SessionSpec,
    await_guest_task_close_bounded, clear_idle_read_timeout, cli_ack_timeout,
    connect_session_stream, forward_worker_events, guest_subscription_command,
    read_handshake_frame_bounded, read_output_ready_bounded, validate_preview_snapshot_mount,
    validate_worker_mount,
};

#[cfg(target_os = "macos")]
use agents::ContainedVmLaunch;
use agents::microvm::task_protocol::{GuestTaskProtocol, MAX_INPUT_BYTES, write_request};
use agents::{
    AccountLease, AgentCliDriver, AgentEnvironmentCommand, AgentEnvironmentRun, AgentLaunchRequest,
    AgentResumeRequest, AgentRunner, CodexDriver, ContainedFuture, ContainedWorkerBackend,
    ContainedWorkerSession, GuestCommandSpec, GuestLaunchProfile, GuestMcpAdmission,
    GuestRunLaunch, GuestStdinMode, GuestTask, LaneLaunch, LeaseResult, LeaseService, LeaseStatus,
    RepositoryLeaseFence, RunContext, RunLaunch, RunStartFence, RunnerExitEvidence, RunnerLiveness,
    RunnerOutputFrame, RunnerStopVerdict, SystemLeaseClock, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, WorkerTiming, WorktreeAuthority,
    start_owned_contained_worker,
};
use git_engine::{AgentWorktreeIdentity, MICROVM_WORKTREE_GIT_DIRECTORY};
use git2::{Repository, Signature};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use providers::egress::{
    AllowedHost, EGRESS_FIRST_REPLY_TIMEOUT, EgressBody, EgressMethod, EgressPolicy, EgressRequest,
    HttpFuture, HttpResponse, HttpTransport, NoCredentials, PinnedDestination, Resolver,
};
use sha2::Digest;
use shared_errors::microvm::{GuestTaskProtocolViolation, ResidueKind};
use shared_errors::{
    AgentRunError, AgentToolingRejection, Error, HostFailureSource, HostOperation, HostPredicate,
    MicroVmFailureCause, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, WorkerError,
    WorkerResult,
};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, RunGroupId,
    RunKind, RunState, WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::{
    CliSessionId, GitVaneTool, McpServerActivation, ModelField, RunToolGrant,
};
use shared_types::microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestArchitecture, GuestExit, MicroVmState,
    ScratchUsage, SessionDescription, SessionEvent, TeardownReport, TeardownResidue,
};
use shared_types::remote_workers::{WorkerOutcome, WorkerOutputUpdate, WorkerStream};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry, McpServerDefinition,
    McpServerTransport, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};
use store::guest_layer_cache::{GuestLayerCache, InstalledGuestLayer};
use store::{AgentEnvironmentCache, AgentRunRecord, MicroVmRecord, NewMicroVmRecord};
use tempfile::TempDir;

#[path = "contained_output.rs"]
mod contained_output;

struct AllowRunStartFence;

impl RunStartFence for AllowRunStartFence {
    fn publish(
        &self,
        operation: &mut dyn FnMut() -> shared_errors::Result<()>,
    ) -> shared_errors::Result<()> {
        operation()
    }
}

struct RejectRunStartFence {
    run_id: AgentRunId,
}

impl RunStartFence for RejectRunStartFence {
    fn publish(&self, _operation: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        Err(Error::AgentRun {
            reason: AgentRunError::LeaseFenced {
                run_id: self.run_id.to_hex(),
                attempt: RECOVERY_ATTEMPT,
            },
        })
    }
}

const MCP_READ_TIMEOUTS: usize = 3;
const MCP_TEST_HELLO: &[u8] = b"{\"runId\":\"ready\"}\n";
const MCP_CANCELLED_READ_DELAY: Duration = Duration::from_millis(5);
const MCP_CANCELLED_READ_DEADLINE: Duration = Duration::from_millis(25);
const MCP_CANCELLED_RELEASE_DEADLINE: Duration = Duration::from_secs(1);
const TEST_GATEWAY_TIMEOUT: Duration = Duration::from_millis(10);
const TEST_EGRESS_OK_STATUS: u16 = 200;
const TEST_EGRESS_ELAPSED_MS: u64 = 0;
const MCP_PARTIAL_FRAME_BYTES: usize = MCP_TEST_HELLO.len() / 2;

struct DroppedMcpFrameStream {
    frame: Cursor<Vec<u8>>,
    started: Option<std::sync::mpsc::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Read for DroppedMcpFrameStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if let Some(started) = self.started.take() {
            let prefix_len = MCP_PARTIAL_FRAME_BYTES.min(bytes.len());
            let prefix = self.frame.read(&mut bytes[..prefix_len])?;
            started.send(()).expect("signal pending MCP frame read");
            self.release
                .recv_timeout(MCP_CANCELLED_RELEASE_DEADLINE)
                .expect("release pending MCP frame read");
            let suffix = self.frame.read(&mut bytes[prefix..])?;
            return Ok(prefix + suffix);
        }
        self.frame.read(bytes)
    }
}

impl Write for DroppedMcpFrameStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl VmStream for DroppedMcpFrameStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }
}

struct TimeoutThenHelloStream {
    timeouts: Arc<AtomicUsize>,
    hello: Cursor<Vec<u8>>,
    timeout_limit: usize,
    timeout_delay: Duration,
    released: Arc<AtomicBool>,
}

impl Drop for TimeoutThenHelloStream {
    fn drop(&mut self) {
        self.released.store(true, Ordering::Release);
    }
}

impl Read for TimeoutThenHelloStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.timeouts.fetch_add(1, Ordering::AcqRel) < self.timeout_limit {
            std::thread::sleep(self.timeout_delay);
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        }
        self.hello.read(bytes)
    }
}

impl Write for TimeoutThenHelloStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl VmStream for TimeoutThenHelloStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(Cursor::new(Vec::new())))
    }
}

const RETAINED_PEER_READ_TIMEOUT: Duration = Duration::from_millis(200);

fn guest_peer_with_retained_host_descriptor()
-> (std::os::unix::net::UnixStream, std::os::unix::net::UnixStream, McpHostChannel) {
    let (host, guest) = std::os::unix::net::UnixStream::pair().expect("vsock stand-in pair");
    guest.set_read_timeout(Some(RETAINED_PEER_READ_TIMEOUT)).expect("guest read timeout");
    let retained = host.try_clone().expect("framework-owned descriptor stand-in");
    let channel = McpHostChannel::for_test_stream(
        AgentRunId::from_bytes(RUN_BYTES),
        Box::new(host),
        Arc::new(AtomicBool::new(false)),
    )
    .expect("MCP channel over socket pair");
    (guest, retained, channel)
}

#[test]
fn mcp_channel_shutdown_delivers_eof_while_framework_descriptor_lives() {
    let (mut guest, _retained, channel) = guest_peer_with_retained_host_descriptor();
    channel.shutdown().expect("shut MCP channel down");
    let mut byte = [0_u8; 1];
    assert_eq!(guest.read(&mut byte).expect("guest observes host EOF"), 0);
}

#[test]
fn dropping_mcp_channel_without_shutdown_leaves_guest_waiting() {
    let (mut guest, _retained, channel) = guest_peer_with_retained_host_descriptor();
    drop(channel);
    let mut byte = [0_u8; 1];
    let error = guest.read(&mut byte).expect_err("guest still waits for host EOF");
    assert!(matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut));
}

#[tokio::test]
async fn mcp_host_channel_keeps_reading_after_three_timeouts() {
    let timeouts = Arc::new(AtomicUsize::new(0));
    let stream = TimeoutThenHelloStream {
        timeouts: Arc::clone(&timeouts),
        hello: Cursor::new(MCP_TEST_HELLO.to_vec()),
        timeout_limit: MCP_READ_TIMEOUTS,
        timeout_delay: Duration::ZERO,
        released: Arc::new(AtomicBool::new(false)),
    };
    let channel = McpHostChannel::for_test_stream(
        AgentRunId::from_bytes(RUN_BYTES),
        Box::new(stream),
        Arc::new(AtomicBool::new(false)),
    )
    .expect("test MCP channel");
    let bytes = tokio::time::timeout(Duration::from_secs(1), channel.read(MCP_TEST_HELLO.len()))
        .await
        .expect("MCP read deadline")
        .expect("MCP hello");
    assert_eq!(bytes.as_slice(), MCP_TEST_HELLO);
    assert_eq!(timeouts.load(Ordering::Acquire), MCP_READ_TIMEOUTS + 1);
}

#[tokio::test]
async fn mcp_host_channel_dropped_read_releases_stream_before_stop() {
    let released = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let stalled = TimeoutThenHelloStream {
        timeouts: Arc::new(AtomicUsize::new(0)),
        hello: Cursor::new(MCP_TEST_HELLO.to_vec()),
        timeout_limit: usize::MAX,
        timeout_delay: MCP_CANCELLED_READ_DELAY,
        released: Arc::clone(&released),
    };
    let channel = McpHostChannel::for_test_stream(
        AgentRunId::from_bytes(RUN_BYTES),
        Box::new(stalled),
        Arc::clone(&stopping),
    )
    .expect("stalled MCP channel");
    assert!(
        tokio::time::timeout(MCP_CANCELLED_READ_DEADLINE, channel.read(MCP_TEST_HELLO.len()))
            .await
            .is_err()
    );
    drop(channel);
    let released_before_stop = tokio::time::timeout(MCP_CANCELLED_RELEASE_DEADLINE, async {
        while !released.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await;
    stopping.store(true, Ordering::Release);
    released_before_stop.expect("cancelled MCP read releases stream");
}

#[tokio::test]
async fn mcp_host_channel_retains_partial_frame_from_dropped_read() {
    let (started_sender, started_receiver) = std::sync::mpsc::channel();
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    let stream = DroppedMcpFrameStream {
        frame: Cursor::new(MCP_TEST_HELLO.to_vec()),
        started: Some(started_sender),
        release: release_receiver,
    };
    let channel = Arc::new(
        McpHostChannel::for_test_stream(
            AgentRunId::from_bytes(RUN_BYTES),
            Box::new(stream),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("MCP channel"),
    );
    let first_reader = Arc::clone(&channel);
    let dropped_read = tokio::spawn(async move { first_reader.read(MCP_TEST_HELLO.len()).await });
    tokio::time::timeout(
        MCP_CANCELLED_RELEASE_DEADLINE,
        tokio::task::spawn_blocking(move || {
            started_receiver.recv_timeout(MCP_CANCELLED_RELEASE_DEADLINE)
        }),
    )
    .await
    .expect("pending read entered")
    .expect("pending read signal task")
    .expect("pending read signal");
    dropped_read.abort();
    assert!(dropped_read.await.expect_err("read cancelled").is_cancelled());
    release_sender.send(()).expect("release pending read");

    let frame =
        tokio::time::timeout(MCP_CANCELLED_RELEASE_DEADLINE, channel.read(MCP_TEST_HELLO.len()))
            .await
            .expect("retained frame deadline")
            .expect("retained frame");
    assert_eq!(frame.as_slice(), MCP_TEST_HELLO);
}

const PRIVATE_RUNTIME_MODE: u32 = 0o700;

struct DelayedTaskListener {
    attempts: Arc<AtomicUsize>,
    succeed_at: usize,
}

impl BackendDriver for DelayedTaskListener {
    fn stop(&self, _grace: Duration) -> Result<GuestExit> {
        Ok(GuestExit::Lost)
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async { Ok(GuestExit::Lost) })
    }

    fn probe_liveness(&self) -> Result<bool> {
        Ok(true)
    }

    fn connect_vsock(&self, _port: u32) -> Result<Box<dyn VmStream>> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt < self.succeed_at {
            Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: session_id(),
                cause: Some(MicroVmFailureCause::HostSocket),
            })
        } else {
            Ok(Box::new(Cursor::new(Vec::new())))
        }
    }
}

#[test]
fn native_session_connect_waits_for_guest_task_listener() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = BackendHandle::from_driver(Box::new(DelayedTaskListener {
        attempts: Arc::clone(&attempts),
        succeed_at: 2,
    }));
    let stream = connect_session_stream(&backend, &session_id());
    assert!(stream.is_ok());
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
}

#[cfg(target_os = "macos")]
#[test]
fn worker_teardown_cleans_retained_template_with_session_backend() {
    use agents::microvm::session::stop_worker_with_backend_for_test;

    let backend = || {
        BackendHandle::from_driver(Box::new(DelayedTaskListener {
            attempts: Arc::new(AtomicUsize::new(0)),
            succeed_at: 0,
        }))
    };
    let id = session_id();
    let (called, report) = stop_worker_with_backend_for_test(&id, backend(), false);
    assert!(called);
    assert!(report.expect("clean teardown").residue.is_empty());

    let (called, result) = stop_worker_with_backend_for_test(&id, backend(), true);
    assert!(called);
    let Error::MicroVmTeardown { residue, .. } = result.expect_err("retained actor residue") else {
        panic!("teardown must report residue");
    };
    assert_eq!(residue.len(), 2);
    assert!(residue.iter().any(|item| item.kind == ResidueKind::VmProcess));
    assert!(residue.iter().any(|item| item.kind == ResidueKind::Overlay));
}

#[cfg(target_os = "macos")]
const TEST_VM_STOP_EXIT_TIMEOUT: Duration = Duration::from_millis(500);

#[cfg(target_os = "macos")]
#[test]
fn worker_vm_stop_waits_for_stopping_after_rejected_shutdown_request() {
    use agents::microvm::backend::macos_stop_virtual_machine_for_test;
    use objc2_virtualization::VZVirtualMachineState;

    let mut states = VecDeque::from([
        VZVirtualMachineState::Running,
        VZVirtualMachineState::Stopping,
        VZVirtualMachineState::Stopping,
        VZVirtualMachineState::Stopped,
    ]);
    let mut observed = 0;
    let result = macos_stop_virtual_machine_for_test(
        &session_id(),
        Duration::ZERO,
        TEST_VM_STOP_EXIT_TIMEOUT,
        || {
            observed += 1;
            Ok(states.pop_front().expect("bounded VM state sample"))
        },
        || Ok(false),
        |_| panic!("a stopping VM must not be force stopped"),
    );

    assert!(observed >= 4);
    assert!(states.is_empty());
    assert_eq!(result.expect("wait for terminal VM state"), GuestExit::Lost);
}

#[cfg(target_os = "macos")]
#[test]
fn worker_vm_stop_waits_after_grace_expires_while_stopping() {
    use agents::microvm::backend::macos_stop_virtual_machine_for_test;
    use objc2_virtualization::VZVirtualMachineState;

    let mut states = VecDeque::from([
        VZVirtualMachineState::Running,
        VZVirtualMachineState::Stopping,
        VZVirtualMachineState::Stopping,
        VZVirtualMachineState::Stopping,
        VZVirtualMachineState::Stopped,
    ]);
    let mut observed = 0;
    let result = macos_stop_virtual_machine_for_test(
        &session_id(),
        Duration::ZERO,
        TEST_VM_STOP_EXIT_TIMEOUT,
        || {
            observed += 1;
            Ok(states.pop_front().expect("bounded VM state sample"))
        },
        || Ok(true),
        |_| panic!("a stopping VM must not be force stopped"),
    );

    assert!(observed >= 5);
    assert!(states.is_empty());
    assert_eq!(result.expect("wait beyond shutdown grace"), GuestExit::Lost);
}

#[cfg(target_os = "macos")]
#[test]
fn worker_vm_stop_waits_for_terminal_state_after_force_callback() {
    use agents::microvm::backend::macos_stop_virtual_machine_for_test;
    use objc2_virtualization::VZVirtualMachineState;

    let mut states = VecDeque::from([
        VZVirtualMachineState::Running,
        VZVirtualMachineState::Running,
        VZVirtualMachineState::Stopping,
        VZVirtualMachineState::Stopped,
    ]);
    let mut observed = 0;
    let mut forced = 0;
    let result = macos_stop_virtual_machine_for_test(
        &session_id(),
        Duration::ZERO,
        TEST_VM_STOP_EXIT_TIMEOUT,
        || {
            observed += 1;
            Ok(states.pop_front().expect("bounded VM state sample"))
        },
        || Ok(false),
        |_| {
            forced += 1;
            Ok(())
        },
    );

    assert!(observed >= 4);
    assert!(states.is_empty());
    assert_eq!(forced, 1);
    assert_eq!(result.expect("wait after force completion"), GuestExit::Lost);
}

#[cfg(target_os = "macos")]
#[test]
fn worker_vm_stop_timeout_keeps_typed_process_residue() {
    use agents::microvm::backend::macos_stop_virtual_machine_for_test;
    use objc2_virtualization::VZVirtualMachineState;

    let id = session_id();
    let mut observed = 0;
    let result = macos_stop_virtual_machine_for_test(
        &id,
        Duration::ZERO,
        Duration::ZERO,
        || {
            observed += 1;
            Ok(VZVirtualMachineState::Stopping)
        },
        || Ok(false),
        |_| panic!("a stopping VM must not be force stopped"),
    );

    assert!(observed >= 3);
    let Error::MicroVmTeardown { session_id: stopped, residue } =
        result.expect_err("bounded wait refuses live VM")
    else {
        panic!("expected typed teardown residue");
    };
    assert_eq!(stopped, id);
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].kind, ResidueKind::VmProcess);
    assert_eq!(residue[0].identifier, id.as_str());
}

#[test]
fn native_worker_connect_retries_listener_and_preserves_typed_failure() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = BackendHandle::from_driver(Box::new(DelayedTaskListener {
        attempts: Arc::clone(&attempts),
        succeed_at: 2,
    }));
    assert!(agents::microvm::session::connect_worker_stream(&backend, &session_id()).is_ok());
    assert_eq!(attempts.load(Ordering::SeqCst), 3);

    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = BackendHandle::from_driver(Box::new(DelayedTaskListener {
        attempts: Arc::clone(&attempts),
        succeed_at: usize::MAX,
    }));
    assert!(matches!(
        agents::microvm::session::connect_worker_stream_with_wait_for_test(
            &backend,
            &session_id(),
            Duration::ZERO
        ),
        Err(Error::MicroVmFailed {
            stage: MicroVmStage::Stream,
            cause: Some(MicroVmFailureCause::HostSocket),
            ..
        })
    ));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn native_handshake_reader_rejects_silent_guest_within_deadline() {
    let (mut host, _guest) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    let started = Instant::now();
    let result = read_handshake_frame_bounded(&mut host, &session_id(), Duration::from_millis(20));
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn native_handshake_reader_preserves_version_skew()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(1);
    const VERSION_OFFSET: usize = agents::microvm::protocol::FRAME_LENGTH_PREFIX_BYTES;
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    let mut frame = GuestFrame::new(
        GuestChannel::Control,
        session_id(),
        [0; HOST_NONCE_BYTES],
        1,
        Vec::new(),
        agents::microvm::protocol::FrameLimits::default(),
    )?
    .encode(agents::microvm::protocol::FrameLimits::default())?;
    frame[VERSION_OFFSET] = PROTOCOL_VERSION + 1;
    guest.write_all(&frame)?;
    assert!(matches!(
        read_handshake_frame_bounded(&mut host, &session_id(), HANDSHAKE_DEADLINE),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::GuestProtocolVersionSkew { expected, observed },
        }) if expected == PROTOCOL_VERSION && observed == PROTOCOL_VERSION + 1
    ));
    Ok(())
}

#[test]
fn native_handshake_reader_rejects_task_protocol_ack() {
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    guest.write_all(b"\0\0\0\x04ACK1").expect("task acknowledgement");
    let result = read_handshake_frame_bounded(&mut host, &session_id(), Duration::from_millis(100));
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

const NATIVE_READ_DEADLINE: Duration = Duration::from_secs(1);
const NATIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(7);
const NATIVE_SILENT_DEADLINE: Duration = Duration::from_millis(20);
const NATIVE_SLOW_REAP: Duration = Duration::from_millis(300);
const CHECK_FAILURE_CODE: i32 = 7;
const CLEANUP_FAILURE_BYTE: u8 = 0;
const INVALID_TRAILING_BYTE: u8 = u8::MAX;

#[test]
fn native_bounded_read_preserves_socket_timeout()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    host.set_read_timeout(Some(NATIVE_IDLE_TIMEOUT))?;
    let original_timeout = host.read_timeout()?;
    let frame = GuestFrame::new(
        GuestChannel::Control,
        session_id(),
        [0; HOST_NONCE_BYTES],
        1,
        Vec::new(),
        agents::microvm::protocol::FrameLimits::default(),
    )?;
    guest.write_all(&frame.encode(agents::microvm::protocol::FrameLimits::default())?)?;
    assert_eq!(
        read_handshake_frame_bounded(&mut host, &session_id(), NATIVE_READ_DEADLINE)?,
        frame
    );
    assert_eq!(host.read_timeout()?, original_timeout);
    Ok(())
}

#[test]
fn native_task_close_reads_eof_on_shutdown_socket()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (mut host, _guest) = std::os::unix::net::UnixStream::pair()?;
    host.shutdown(std::net::Shutdown::Both)?;
    await_guest_task_close_bounded(
        &mut host,
        &session_id(),
        Instant::now() + NATIVE_READ_DEADLINE,
    )?;
    Ok(())
}

fn native_check_exit_after_peer_close(
    code: i32,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let (host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    let mut terminal = vec![GUEST_EXIT_KIND];
    terminal.extend_from_slice(&code.to_be_bytes());
    terminal.push(CLEANUP_FAILURE_BYTE);
    guest.write_all(&guest_frame(&terminal))?;
    drop(guest);
    let host = std::cell::RefCell::new(host);
    let deadline = Instant::now() + NATIVE_READ_DEADLINE;
    let mut protocol = GuestTaskProtocol::new();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(WORKER_EVENT_QUEUE_CAPACITY);
    forward_worker_events(
        || protocol.next(&mut *host.borrow_mut(), deadline),
        || await_guest_task_close_bounded(&mut *host.borrow_mut(), &session_id(), deadline),
        || Ok(()),
        sender,
    );
    assert!(matches!(receiver.blocking_recv(), Some(Ok(SessionEvent::Exited {
        outcome: GuestExit::Code { code: observed }, ..
    })) if observed == code));
    assert!(receiver.blocking_recv().is_none());
    Ok(())
}

#[test]
fn native_check_success_survives_peer_close() -> std::result::Result<(), Box<dyn std::error::Error>>
{
    native_check_exit_after_peer_close(0)
}

#[test]
fn native_check_failure_survives_peer_close() -> std::result::Result<(), Box<dyn std::error::Error>>
{
    native_check_exit_after_peer_close(CHECK_FAILURE_CODE)
}

#[test]
fn native_task_close_drains_failure_bytes_before_eof()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    guest.write_all(&[CLEANUP_FAILURE_BYTE])?;
    drop(guest);
    assert!(matches!(
        await_guest_task_close_bounded(
            &mut host,
            &session_id(),
            Instant::now() + NATIVE_READ_DEADLINE
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::CleanupFailed {
                marker: CLEANUP_FAILURE_BYTE
            }),
        })
    ));
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    guest.write_all(&[INVALID_TRAILING_BYTE])?;
    drop(guest);
    assert!(matches!(
        await_guest_task_close_bounded(
            &mut host,
            &session_id(),
            Instant::now() + NATIVE_READ_DEADLINE
        ),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::TrailingByte {
                observed: INVALID_TRAILING_BYTE
            }),
        })
    ));
    Ok(())
}

#[test]
fn native_task_close_still_requires_peer_eof_before_deadline()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (mut host, _guest) = std::os::unix::net::UnixStream::pair()?;
    let started = Instant::now();
    assert!(matches!(
        await_guest_task_close_bounded(&mut host, &session_id(), started + NATIVE_SILENT_DEADLINE),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        })
    ));
    assert!(started.elapsed() < NATIVE_READ_DEADLINE);
    Ok(())
}

#[test]
fn native_ready_waits_for_slow_reap_and_bounds_partial_frame()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    let release = std::thread::spawn(move || {
        std::thread::sleep(NATIVE_SLOW_REAP);
        guest.write_all(b"RDY1").expect("ready after reap");
    });
    let started = Instant::now();
    await_guest_task_close_bounded(&mut host, &session_id(), started + NATIVE_READ_DEADLINE)?;
    assert!(started.elapsed() >= NATIVE_SLOW_REAP);
    release.join().expect("guest joined");
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair()?;
    guest.write_all(b"R")?;
    assert!(matches!(
        await_guest_task_close_bounded(
            &mut host,
            &session_id(),
            Instant::now() + NATIVE_SILENT_DEADLINE
        ),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestTaskTimedOut, .. })
    ));
    Ok(())
}

#[test]
fn output_registration_ready_is_consumed_before_budgeted_stdout() {
    const READY: &[u8] = b"gitvane-service: session ready\n";
    const OUTPUT_BUDGET: usize = 1;
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    let id = session_id();
    let nonce = [7_u8; HOST_NONCE_BYTES];
    let ready = GuestFrame::new(
        GuestChannel::Stdio(StdioChannel::Stdout),
        id.clone(),
        nonce,
        1,
        READY.to_vec(),
        agents::microvm::protocol::FrameLimits::default(),
    )
    .expect("ready frame");
    let stdout = GuestFrame::new(
        GuestChannel::Stdio(StdioChannel::Stdout),
        id.clone(),
        nonce,
        2,
        b"x".to_vec(),
        agents::microvm::protocol::FrameLimits::default(),
    )
    .expect("agent output frame");
    guest
        .write_all(
            &ready.encode(agents::microvm::protocol::FrameLimits::default()).expect("encode ready"),
        )
        .expect("write ready");
    guest
        .write_all(
            &stdout
                .encode(agents::microvm::protocol::FrameLimits::default())
                .expect("encode output"),
        )
        .expect("write output");
    read_output_ready_bounded(&mut host, &id, &nonce).expect("consume readiness");
    let recorded =
        GuestFrame::read_from(&mut host, agents::microvm::protocol::FrameLimits::default())
            .expect("read agent output");
    assert_eq!(recorded.channel(), GuestChannel::Stdio(StdioChannel::Stdout));
    assert_eq!(recorded.payload(), b"x");
    assert_ne!(recorded.payload(), READY);
    assert_eq!(recorded.payload().len(), OUTPUT_BUDGET);
}

#[test]
fn output_registration_rejects_unexpected_acknowledgement() {
    let (mut host, mut guest) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    let id = session_id();
    let nonce = [7_u8; HOST_NONCE_BYTES];
    let frame = GuestFrame::new(
        GuestChannel::Stdio(StdioChannel::Stderr),
        id.clone(),
        nonce,
        1,
        b"gitvane-service: session ready\n".to_vec(),
        agents::microvm::protocol::FrameLimits::default(),
    )
    .expect("invalid readiness frame");
    guest
        .write_all(
            &frame
                .encode(agents::microvm::protocol::FrameLimits::default())
                .expect("encode invalid frame"),
        )
        .expect("write invalid frame");
    assert!(matches!(
        read_output_ready_bounded(&mut host, &id, &nonce),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

#[test]
fn console_tail_keeps_only_the_last_bounded_bytes() {
    let tail = ConsoleTail::new(session_id());
    tail.record(&vec![b'a'; CONSOLE_TAIL_BYTES]).expect("initial console");
    tail.record(b"xyz").expect("later console");
    let snapshot = tail.snapshot().expect("console snapshot");
    assert_eq!(snapshot.len(), CONSOLE_TAIL_BYTES);
    assert_eq!(&snapshot[CONSOLE_TAIL_BYTES - 3..], b"xyz");
    assert!(snapshot[..CONSOLE_TAIL_BYTES - 3].iter().all(|byte| *byte == b'a'));
}

#[test]
fn output_stream_remains_readable_after_idle_socket_timeout() {
    let (mut reader, mut writer) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    reader.set_read_timeout(Some(Duration::from_millis(20))).expect("initial timeout");
    clear_idle_read_timeout(&reader, &session_id(), MicroVmStage::Handshake)
        .expect("clear idle timeout");
    let sender = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        writer.write_all(b"frame").expect("write after idle period");
    });
    let mut bytes = [0_u8; 5];
    reader.read_exact(&mut bytes).expect("read after idle period");
    sender.join().expect("writer thread");
    assert_eq!(&bytes, b"frame");
}

#[test]
fn detached_preview_snapshot_mount_refuses_symlink() {
    let directory = tempfile::tempdir().expect("directory");
    let snapshot = directory.path().join("snapshot");
    std::fs::create_dir(&snapshot).expect("snapshot");
    let held = std::fs::File::open(&snapshot).expect("held snapshot");
    std::fs::rename(&snapshot, directory.path().join("original")).expect("rename");
    std::os::unix::fs::symlink(directory.path().join("original"), &snapshot).expect("symlink");
    assert!(matches!(
        validate_preview_snapshot_mount(&held, &snapshot),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree
        })
    ));
}

#[test]
fn detached_preview_snapshot_mount_refuses_replaced_directory() {
    let directory = tempfile::tempdir().expect("directory");
    let snapshot = directory.path().join("snapshot");
    std::fs::create_dir(&snapshot).expect("snapshot");
    let held = std::fs::File::open(&snapshot).expect("held snapshot");
    std::fs::rename(&snapshot, directory.path().join("original")).expect("rename");
    std::fs::create_dir(&snapshot).expect("replacement");
    assert!(matches!(
        validate_preview_snapshot_mount(&held, &snapshot),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree
        })
    ));
}
const RUN_BYTES: [u8; 16] = [31; 16];
const WORKTREE_BYTES: [u8; 16] = [41; 16];
const FENCE: u64 = 17;
const RECOVERY_ATTEMPT: u64 = 1;
const VCPUS: u8 = 2;
const MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const SCRATCH_BYTES: u64 = 4096;
const OUTPUT_BYTES: u64 = 64 * 1024;
const STREAM_FRAME_BYTES: usize = 512;
const STREAM_FRAME_COUNT: usize = 16;
const EMPTY_FRAME_OUTPUT_LIMIT: u64 = 64;
const EMPTY_FRAME_FLOOD_COUNT: usize = 128;
const RUNTIME: Duration = Duration::from_secs(60);
#[cfg(target_os = "macos")]
const WORKER_STOP_DEADLINE: Duration = Duration::from_secs(2);
#[cfg(any(target_os = "linux", target_os = "macos"))]
const WORKER_MANIFEST_BYTES: &[u8] = b"worker manifest";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const WORKER_KERNEL_BYTES: &[u8] = b"worker kernel";
const REVISION: u64 = 1;
const DOORBELL_REPLY: &[u8] = b"\0\0\0\x04ACK1\0\0\0\x06\x03\0\0\0\0\0";
const CLI_OUTPUT: &[u8] = b"CLI output";
const CLI_EXIT: &[u8] = &[3, 0, 0, 0, 0, 0];
const CLI_FRAME_BURST: usize = SESSION_EVENT_QUEUE_CAPACITY + 8;
const MANIFEST_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_BYTES: &[u8] = b"fake immutable guest base";
const INITIAL_COMMIT: &str = "initial";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const STOP_GRACE: Duration = Duration::from_millis(10);
const EXT4_SUPERBLOCK_OFFSET: u64 = 1024;
const EXT4_BLOCK_COUNT_OFFSET: u64 = 4;
const EXT4_FREE_COUNT_OFFSET: u64 = 12;
const EXT4_BLOCK_SIZE_OFFSET: u64 = 24;
const EXT4_MAGIC_OFFSET: u64 = 56;
const EXT4_BLOCK_COUNT: u32 = 4;
const EXT4_MAGIC: [u8; 2] = [0x53, 0xef];
const SLOW_GUEST_MCP_EXCHANGE: Duration = Duration::from_secs(3);
const GUEST_MCP_TEST_DEADLINE: Duration = Duration::from_millis(2500);
const GUEST_MCP_SERVER_ID: &str = "server";
const GUEST_REPLY_SEQUENCE_STEP: u64 = 1;
const GUEST_MCP_HTTP_URL: &str = "http://127.0.0.1:4317/approved";
const GUEST_MCP_TOOL_NAME: &str = "repository_status";
const GUEST_MCP_EXPIRATION: i64 = i64::MAX;
const GUEST_MCP_ACTIVATION_TIME: i64 = 1;
const GUEST_MCP_FILE_PATH: &str = "tools/server";
const GUEST_MCP_FILE_BYTES: &[u8] = b"\x7fELFguest executable bytes";
const GUEST_MCP_FILE_MODE: u32 = 0o700;
const DIGEST_BYTES: usize = 32;
const SESSION_ID_HEX_BYTES: usize = 32;
const UNCONSUMED_EVENT_COUNT: usize = 40;
const SESSION_EVENT_QUEUE_CAPACITY: usize = 32;
const EGRESS_DECISION_EVENT_RESERVATION: usize = 8;
const EMERGENCY_EVENT_RESERVATION: usize = 5 + EGRESS_DECISION_EVENT_RESERVATION;
const TERMINAL_EVENT_RESERVATION: usize = 1;
const TRUNCATION_EVENT_RESERVATION: usize = 1;
const QUEUE_FILL_WAIT: Duration = Duration::from_millis(100);
const EVENT_WAIT: Duration = Duration::from_secs(2);
const NO_REPLY_DELAY: Duration = Duration::from_secs(3);
const CONTAINED_OUTPUT_CAPACITY: usize = 8;
const CONTAINED_WAIT: Duration = Duration::from_secs(2);
const CONTAINED_TIMEOUT_WAIT: Duration = Duration::from_millis(200);
const CONTAINED_DRAIN_EVENT_DELAY: Duration = Duration::from_millis(100);
const CONTAINED_HEARTBEAT: Duration = Duration::from_millis(10);
const CONTAINED_RUNTIME: Duration = Duration::from_secs(60);
const CONTAINED_PROFILE: &str = "/bin/sh";
const CONTAINED_GUEST_PROGRAM: &str = "codex";
const ON_DEMAND_CLI_LAYER_BYTES: &[u8] = b"on-demand codex layer";
const CONTAINED_MODEL: &str = "gpt-5";
const OVERRIDE_GUEST_PROGRAM: &str = "claude";
const OVERRIDE_GUEST_ARGUMENT: &str = "--review";
const CODEX_GUEST_OVERRIDE: &str = "--skip-git-repo-check";
const OVERRIDE_GUEST_ENVIRONMENT: &str = "GITVANE_GUEST_MODE";
const OVERRIDE_GUEST_VALUE: &str = "review";

fn contained_guest_launch() -> GuestLaunchProfile {
    GuestLaunchProfile {
        program: CONTAINED_GUEST_PROGRAM.to_owned(),
        arguments: Vec::new(),
        environment_names: Vec::new(),
    }
}

fn contained_model() -> ModelField {
    ModelField::new(CONTAINED_MODEL.to_owned()).expect("model")
}
const CONTAINED_OWNER: &str = "contained-owner";
const CONTAINED_TASK: &str = "contained-task";
const TEST_OUTPUT: &str = "guest stdout";
const TEST_OUTPUT_REPEATS: usize = 1500;
const EXPECTED_CONTAINED_UPDATES: usize = 5;
const TEST_ERROR: &str = "guest stderr";
const TEST_DROPPED: u64 = 7;
const TEST_EXIT_CODE: i32 = 12;
const TEST_EGRESS_HOST: &str = "blocked.example";
const LARGE_EGRESS_BYTES: usize = shared_types::microvm::MAX_SESSION_EVENT_BYTES * 2 + 17;
const LARGE_EGRESS_URL: &str = "https://allowed.example.test/large";
const TEST_EGRESS_MAILBOX_CREDITS: u32 = 64;
const SLOW_SCAN_OVERDUE: Duration = Duration::from_millis(300);
const WORKTREE_MONITOR_TEST_DEADLINE: Duration = Duration::from_secs(2);
const WORKTREE_SCAN_STOP_TEST_DEADLINE: Duration = Duration::from_secs(3);
const WORKTREE_SCAN_STOP_OVERDUE: Duration = Duration::from_millis(1200);
const REVALIDATION_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;
const EMPTY_FRAME_FLOOD_FRAMES: u64 = REVALIDATION_OUTPUT_BYTES / 2;
const EXPECTED_SCAN_GUEST_EVENTS: usize = 2;
const EXPECTED_SCAN_EGRESS_DENIALS: usize = 1;
const EXPECTED_SCAN_EGRESS_REPLIES: usize = 1;
const MIN_DRAINED_SCAN_FRAMES: usize = 1;
const SCAN_EGRESS_CREDIT: u32 = 1;
const STOP_SCAN_RUN_ATTEMPT: u64 = 1;
const INSPECTION_MONITOR_EXIT_DEADLINE: Duration = Duration::from_secs(5);
const FAILED_STATE_LOG: &str = "failed";
const EXPECTED_STOP_SCAN_COUNT: usize = 1;
const SCAN_OUTPUT: &[u8] = b"scan-progress";
const INVALID_SCAN_EGRESS_REQUEST: &[u8] = b"{}";
const SLOW_EGRESS_CHUNK_INTERVAL: Duration = Duration::from_secs(100);
const SLOW_EGRESS_RUNTIME: Duration = Duration::from_secs(5 * 60);
const TEST_INVALID_OUTPUT: &[u8] = b"guest \xff";
const TEST_LOSSY_OUTPUT: &str = "guest \u{fffd}";
const MOUNT_LINK: &str = "outside-link";
const MOUNT_OUTSIDE_FILE: &str = "README.md";
const FIRST_EVENT_SEQUENCE: u64 = 1;
const EXIT_EVENT_SEQUENCE: u64 = 2;
const SUCCESS_EXIT_CODE: i32 = 0;
const WORKER_EVENT_QUEUE_CAPACITY: usize = 32;
const WORKER_EVENT_BURST: usize = WORKER_EVENT_QUEUE_CAPACITY + 8;
const DESCENDANT_COMMAND: &str = "/bin/sleep";
const DESCENDANT_SECONDS: &str = "30";
#[cfg(target_os = "linux")]
const PROC_START_FIELD_INDEX: usize = 19;

type Log = Arc<Mutex<Vec<&'static str>>>;
type GatewayStream = mpsc::Receiver<Result<Option<Vec<u8>>>>;
type EgressReply = (u64, Vec<u8>);
type EgressReplies = Arc<Mutex<Vec<EgressReply>>>;
const BLOCKING_MCP_READ_TIMEOUT: Duration = Duration::from_secs(5);
const BLOCKING_MCP_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const BLOCKING_MCP_READ_BYTES: usize = 1;
const BLOCKING_MCP_REQUEST: &[u8] = b"?";
const BLOCKING_MCP_RESPONSE: &[u8] = b"!";

fn write_scratch_usage(scratch_path: &Path, free_blocks: u32) {
    let mut disk = fs::OpenOptions::new().write(true).open(scratch_path).expect("scratch disk");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + EXT4_BLOCK_COUNT_OFFSET)).expect("blocks");
    disk.write_all(&EXT4_BLOCK_COUNT.to_le_bytes()).expect("blocks");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + EXT4_FREE_COUNT_OFFSET))
        .expect("free blocks");
    disk.write_all(&free_blocks.to_le_bytes()).expect("free blocks");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + EXT4_BLOCK_SIZE_OFFSET))
        .expect("block size");
    disk.write_all(&0_u32.to_le_bytes()).expect("block size");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + EXT4_MAGIC_OFFSET)).expect("magic");
    disk.write_all(&EXT4_MAGIC).expect("magic");
}

struct ContainedAuthority {
    path: PathBuf,
    common: PathBuf,
}

impl WorktreeAuthority for ContainedAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }

    fn common_repository_path(&self) -> &Path {
        &self.common
    }

    fn validate(&self) -> LeaseResult<()> {
        Ok(())
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}

struct FakeContainedSession {
    events: tokio::sync::mpsc::Receiver<SessionEvent>,
    acknowledged: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    stop_gate: Option<Arc<Notify>>,
    report: TeardownReport,
    panic_on_event: bool,
    hang_ack: bool,
    descendant: Option<Arc<FakeDescendant>>,
}

struct FakeDescendant {
    child: Mutex<Child>,
}

impl FakeDescendant {
    fn running(&self) -> bool {
        self.child.lock().expect("descendant lock").try_wait().expect("descendant status").is_none()
    }

    fn stop(&self) {
        let mut child = self.child.lock().expect("descendant lock");
        child.kill().expect("descendant kill");
        child.wait().expect("descendant reap");
    }
}

impl Drop for FakeDescendant {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl ContainedWorkerSession for FakeContainedSession {
    fn session_id(&self) -> MicroVmSessionId {
        self.report.session_id.clone()
    }

    fn acknowledge(&mut self, _task: &GuestTask) -> ContainedFuture<'_, ()> {
        self.acknowledged.store(true, Ordering::Release);
        let hang_ack = self.hang_ack;
        Box::pin(async move {
            if hang_ack {
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        if self.panic_on_event {
            panic!("session event panic");
        }
        assert!(self.acknowledged.load(Ordering::Acquire));
        Box::pin(async { Ok(self.events.recv().await) })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let gate = self.stop_gate.clone();
        let report = self.report.clone();
        let descendant = self.descendant.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            if let Some(descendant) = descendant {
                descendant.stop();
            }
            Ok(report)
        })
    }
}

struct FakeContainedBackend {
    available: bool,
    started: Arc<AtomicBool>,
    session: Mutex<Option<FakeContainedSession>>,
    forced: Arc<AtomicBool>,
}

impl ContainedWorkerBackend for FakeContainedBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        if !self.available {
            return Err(WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InsufficientIsolation,
            }));
        }
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        Ok(session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        self.started.store(true, Ordering::Release);
        let session = self.session.lock().expect("session lock").take();
        Box::pin(async move {
            let session = session.ok_or(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })?;
            Ok(Box::new(session) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_contained_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<()> {
        self.forced.store(true, Ordering::Release);
        Ok(())
    }
}

fn contained_task() -> GuestTask {
    contained_task_with_runtime(CONTAINED_RUNTIME)
}

fn contained_task_with_runtime(max_runtime: Duration) -> GuestTask {
    contained_task_with_drain(max_runtime, CONTAINED_WAIT)
}

fn contained_task_with_drain(max_runtime: Duration, drain_deadline: Duration) -> GuestTask {
    contained_task_with_output_updates(
        max_runtime,
        drain_deadline,
        agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES,
    )
}

fn contained_task_with_output_updates(
    max_runtime: Duration,
    drain_deadline: Duration,
    output_updates: usize,
) -> GuestTask {
    let profile =
        WorkerProcessProfile::new(PathBuf::from(CONTAINED_PROFILE), Vec::new(), Vec::new())
            .expect("profile");
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime,
            termination_grace: CONTAINED_WAIT,
            drain_deadline,
            output_updates,
        },
    })
    .expect("task")
}

fn contained_backend(
    available: bool,
    events: tokio::sync::mpsc::Receiver<SessionEvent>,
    report: TeardownReport,
    stop_gate: Option<Arc<Notify>>,
    panic_on_event: bool,
) -> (Arc<dyn ContainedWorkerBackend>, Arc<AtomicBool>, Arc<AtomicBool>, Arc<AtomicBool>) {
    let started = Arc::new(AtomicBool::new(false));
    let acknowledged = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(FakeContainedBackend {
        available,
        started: Arc::clone(&started),
        session: Mutex::new(Some(FakeContainedSession {
            events,
            acknowledged: Arc::clone(&acknowledged),
            stopping: Arc::clone(&stopping),
            stop_gate,
            report,
            panic_on_event,
            hang_ack: false,
            descendant: None,
        })),
        forced: Arc::new(AtomicBool::new(false)),
    });
    (backend, started, acknowledged, stopping)
}

fn clean_contained_report() -> TeardownReport {
    TeardownReport {
        session_id: session_id(),
        scratch_usage: ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

fn contained_service(fixture: &Fixture) -> (Arc<LeaseService>, agents::WorktreeHandle) {
    let service = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).expect("service"));
    let authority: Arc<dyn WorktreeAuthority> = Arc::new(ContainedAuthority {
        path: fixture.worktree.canonical_path.clone(),
        common: fixture._root.path().join("checkout"),
    });
    let handle = service.register_worktree(authority).expect("worktree");
    (service, handle)
}

fn contained_timing() -> WorkerTiming {
    WorkerTiming { ttl: CONTAINED_RUNTIME, heartbeat_interval: CONTAINED_HEARTBEAT }
}

const GUEST_ACK: &[u8] = b"ACK1";
const GUEST_EXIT_WITH_RESIDUE: [u8; 6] = [3, 0, 0, 0, 0, 1];
const GUEST_TIMEOUT_FRAME: &[u8] = &[5];
const MEASURED_IO_FILE: &str = "ngg-microvm-bench-payload";
const MEASURED_IO_DIRECTORY_PREFIX: &str = "ngg-microvm-bench-";
const MEASURED_IO_BYTE: u8 = b'Z';
const MEASURED_IO_WRONG_BYTE: u8 = b'X';
const MALFORMED_IO_TIMING: &[u8] = b"invalid timing";
const MEASURED_IO_BYTES: usize = 1024 * 1024;
const MEASURED_IO_MODE: u32 = 0o644;
const MEASURED_IO_PROGRAM: &str = "/bin/python3";
const MEASURED_WRITE_START_NS: u64 = 1;
const MEASURED_WRITE_END_NS: u64 = 2;
const MEASURED_READ_END_NS: u64 = 3;
const GUEST_REQUEST_PREFIX_BYTES: usize = 4;
const GUEST_REQUEST_COMMAND_INDEX: usize = 8;
const GUEST_REQUEST_WORKSPACE_INDEX: usize = 23;
const GUEST_REQUEST_SETUP_MODE: u8 = 2;
const GUEST_REQUEST_AGENT_OVERLAY_MODE: u8 = 3;
const GUEST_REQUEST_MAGIC: &[u8] = b"GVT1";
const GUEST_CLI_REQUEST_MAGIC: &[u8] = b"GVT2";
const GUEST_BUNDLE_REQUEST_MAGIC: &[u8] = b"GVT3";
const GUEST_FIRST_OUTPUT_SCRIPT: &[u8] = b"printf x";
const GUEST_IO_SCRIPT: &[u8] = include_bytes!("../../../../tools/benchmarks/microvm/guest_io.py");
const GUEST_ACK_FRAME_BYTES: usize = 8;
const GUEST_INVALID_LENGTH_FRAME: [u8; 4] = [0; 4];
const GUEST_STDOUT_KIND: u8 = 1;
const GUEST_EXIT_KIND: u8 = 3;
const SETUP_SUCCESS_CODE: u8 = 0;
const SETUP_FAILURE_CODE: u8 = 7;
const BLOCKED_GUEST_READ: Duration = Duration::from_secs(9);
const BLOCKED_GUEST_CHECK: Duration = Duration::from_millis(100);

fn guest_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame =
        u32::try_from(payload.len()).expect("guest frame length").to_be_bytes().to_vec();
    frame.extend_from_slice(payload);
    frame
}

fn guest_channel(terminal: &[u8]) -> Cursor<Vec<u8>> {
    let mut frames = guest_frame(GUEST_ACK);
    frames.extend_from_slice(&guest_frame(terminal));
    Cursor::new(frames)
}

struct ProtocolContainedSession {
    protocol: GuestTaskProtocol,
    channel: Cursor<Vec<u8>>,
    request: Vec<u8>,
    event_delay: Option<Duration>,
    event_ready_at: Option<Instant>,
    ack_gate: Option<Arc<Notify>>,
    stop_gate: Option<Arc<Notify>>,
    acknowledging: Arc<AtomicBool>,
    executing: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    descendant: Option<Arc<FakeDescendant>>,
    report: TeardownReport,
}

impl ContainedWorkerSession for ProtocolContainedSession {
    fn session_id(&self) -> MicroVmSessionId {
        session_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        let max_runtime = task.limits().max_runtime;
        Box::pin(async move {
            written?;
            self.acknowledging.store(true, Ordering::Release);
            if let Some(gate) = &self.ack_gate {
                gate.notified().await;
            }
            self.protocol.acknowledge(&mut self.channel)?;
            self.event_ready_at =
                self.event_delay.map(|delay| Instant::now() + max_runtime + delay);
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            self.executing.store(true, Ordering::Release);
            if let Some(ready_at) = self.event_ready_at {
                tokio::time::sleep_until(tokio::time::Instant::from_std(ready_at)).await;
            }
            let deadline =
                Instant::now() + CONTAINED_RUNTIME + agents::microvm::task_protocol::FRAME_DRAIN;
            let (event, residue) = self.protocol.next(&mut self.channel, deadline)?;
            assert!(residue);
            Ok(Some(event))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        self.stopping.store(true, Ordering::Release);
        let gate = self.stop_gate.clone();
        let descendant = self.descendant.clone();
        let report = self.report.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            if let Some(descendant) = descendant {
                descendant.stop();
            }
            Ok(report)
        })
    }
}

struct ProtocolContainedBackend {
    session: Mutex<Option<ProtocolContainedSession>>,
}

impl ContainedWorkerBackend for ProtocolContainedBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        agents::microvm::task_protocol::supported(task).map(|_| ()).map_err(WorkerError::Operation)
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        Ok(session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        let session = self.session.lock().expect("protocol session").take();
        Box::pin(async move {
            let session = session.ok_or(Error::MicroVmRefused {
                stage: MicroVmStage::Boot,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })?;
            Ok(Box::new(session) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_contained_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }
}

fn protocol_backend(
    ack_gate: Option<Arc<Notify>>,
    stop_gate: Option<Arc<Notify>>,
    descendant: Option<Arc<FakeDescendant>>,
    report: TeardownReport,
) -> (Arc<dyn ContainedWorkerBackend>, Arc<AtomicBool>, Arc<AtomicBool>, Arc<AtomicBool>) {
    protocol_backend_with_terminal(
        ack_gate,
        stop_gate,
        descendant,
        report,
        &GUEST_EXIT_WITH_RESIDUE,
        None,
    )
}

fn protocol_backend_with_terminal(
    ack_gate: Option<Arc<Notify>>,
    stop_gate: Option<Arc<Notify>>,
    descendant: Option<Arc<FakeDescendant>>,
    report: TeardownReport,
    terminal: &[u8],
    event_delay: Option<Duration>,
) -> (Arc<dyn ContainedWorkerBackend>, Arc<AtomicBool>, Arc<AtomicBool>, Arc<AtomicBool>) {
    let acknowledging = Arc::new(AtomicBool::new(false));
    let executing = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(ProtocolContainedBackend {
        session: Mutex::new(Some(ProtocolContainedSession {
            protocol: GuestTaskProtocol::new(),
            channel: guest_channel(terminal),
            request: Vec::new(),
            event_delay,
            event_ready_at: None,
            ack_gate,
            stop_gate,
            acknowledging: Arc::clone(&acknowledging),
            executing: Arc::clone(&executing),
            stopping: Arc::clone(&stopping),
            descendant,
            report,
        })),
    });
    (backend, acknowledging, executing, stopping)
}

struct HangingStartBackend {
    cleanup: Arc<AtomicBool>,
    forced: Arc<AtomicBool>,
    start_error: bool,
    teardown_fails: bool,
}

impl ContainedWorkerBackend for HangingStartBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        Ok(session_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        _launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        if self.start_error {
            Box::pin(async {
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Boot,
                    reason: MicroVmRefusal::InsufficientIsolation,
                })
            })
        } else {
            Box::pin(std::future::pending())
        }
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        self.cleanup.store(true, Ordering::Release);
        if self.teardown_fails {
            Box::pin(async {
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Stop,
                    reason: MicroVmRefusal::InsufficientIsolation,
                })
            })
        } else {
            Box::pin(async { Ok(clean_contained_report()) })
        }
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<()> {
        self.forced.store(true, Ordering::Release);
        Ok(())
    }
}

#[tokio::test]
async fn vm_start_timeout_forces_stop_and_quarantines_after_failed_teardown() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let cleanup = Arc::new(AtomicBool::new(false));
    let forced = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(HangingStartBackend {
        cleanup: Arc::clone(&cleanup),
        forced: Arc::clone(&forced),
        start_error: false,
        teardown_fails: true,
    });
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_runtime(CONTAINED_TIMEOUT_WAIT),
        backend,
    )
    .expect("start");
    let error = tokio::time::timeout(CONTAINED_WAIT, worker.wait())
        .await
        .expect("bounded wait")
        .outcome
        .expect_err("start timeout refused");
    assert!(matches!(
        *error.error,
        WorkerError::Operation(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty()
    ));
    assert!(cleanup.load(Ordering::Acquire));
    assert!(forced.load(Ordering::Acquire));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Quarantined);
}

#[tokio::test]
async fn vm_start_error_forces_stop_and_quarantines_after_failed_teardown() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let cleanup = Arc::new(AtomicBool::new(false));
    let forced = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(HangingStartBackend {
        cleanup: Arc::clone(&cleanup),
        forced: Arc::clone(&forced),
        start_error: true,
        teardown_fails: true,
    });
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    let error = tokio::time::timeout(CONTAINED_WAIT, worker.wait())
        .await
        .expect("bounded wait")
        .outcome
        .expect_err("start error refused");
    assert!(matches!(
        *error.error,
        WorkerError::Operation(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty()
    ));
    assert!(cleanup.load(Ordering::Acquire));
    assert!(forced.load(Ordering::Acquire));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Quarantined);
}

#[tokio::test]
async fn fake_guest_acknowledgement_timeout_stops_and_quarantines() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (_sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let started = Arc::new(AtomicBool::new(false));
    let acknowledged = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let forced = Arc::new(AtomicBool::new(false));
    let backend = Arc::new(FakeContainedBackend {
        available: true,
        started: Arc::clone(&started),
        session: Mutex::new(Some(FakeContainedSession {
            events,
            acknowledged: Arc::clone(&acknowledged),
            stopping: Arc::clone(&stopping),
            stop_gate: Some(Arc::new(Notify::new())),
            report: clean_contained_report(),
            panic_on_event: false,
            hang_ack: true,
            descendant: None,
        })),
        forced: Arc::clone(&forced),
    });
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_drain(CONTAINED_TIMEOUT_WAIT, CONTAINED_TIMEOUT_WAIT),
        backend,
    )
    .expect("start");
    let error = tokio::time::timeout(CONTAINED_WAIT, worker.wait())
        .await
        .expect("bounded wait")
        .outcome
        .expect_err("acknowledgement timeout refused");
    assert!(matches!(
        *error.error,
        WorkerError::Operation(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty()
    ));
    assert!(started.load(Ordering::Acquire));
    assert!(acknowledged.load(Ordering::Acquire));
    assert!(stopping.load(Ordering::Acquire));
    assert!(forced.load(Ordering::Acquire));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Quarantined);
}

#[tokio::test]
async fn unavailable_vm_refuses_before_spawn() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (_sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let (backend, started, _, _) =
        contained_backend(false, events, clean_contained_report(), None, false);
    let result = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    );
    assert!(matches!(result, Err(WorkerError::Operation(Error::MicroVmRefused { .. }))));
    assert!(!started.load(Ordering::Acquire));
    assert_eq!(service.snapshot().expect("leases").len(), 0);
    let native: Arc<dyn ContainedWorkerBackend> =
        Arc::new(MicroVmWorkerBackend::unavailable(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        }));
    assert!(matches!(
        native.preflight(&contained_task()),
        Err(WorkerError::Operation(Error::MicroVmRefused {
            reason: MicroVmRefusal::InsufficientIsolation,
            ..
        }))
    ));
}

#[tokio::test]
async fn guest_output_and_exit_map_without_loss() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let expected_stdout = TEST_OUTPUT.repeat(TEST_OUTPUT_REPEATS);
    sender
        .send(SessionEvent::Stdout {
            sequence: 1,
            bytes: EventBytes::try_from(expected_stdout.as_bytes().to_vec()).expect("stdout"),
        })
        .await
        .expect("send stdout");
    sender
        .send(SessionEvent::Stderr {
            sequence: 2,
            bytes: EventBytes::try_from(TEST_ERROR.as_bytes().to_vec()).expect("stderr"),
        })
        .await
        .expect("send stderr");
    sender
        .send(SessionEvent::OutputTruncated { sequence: 3, dropped_bytes: TEST_DROPPED })
        .await
        .expect("send truncation");
    sender
        .send(SessionEvent::Exited {
            sequence: 4,
            outcome: GuestExit::Code { code: TEST_EXIT_CODE },
        })
        .await
        .expect("send exit");
    let (backend, started, acknowledged, _) =
        contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    let mut updates = Vec::new();
    while let Some(update) = output.recv().await {
        let finished = update.is_terminal();
        updates.push(update);
        if finished {
            break;
        }
    }
    assert_eq!(updates.len(), EXPECTED_CONTAINED_UPDATES);
    assert!(started.load(Ordering::Acquire));
    assert!(acknowledged.load(Ordering::Acquire));
    let stdout = updates[..2]
        .iter()
        .map(|update| match update {
            WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text } => text.as_str(),
            _ => panic!("unexpected stdout update"),
        })
        .collect::<String>();
    assert_eq!(stdout, expected_stdout);
    assert!(matches!(&updates[2], WorkerOutputUpdate::Chunk { stream: WorkerStream::Stderr, text }
        if text.as_str() == TEST_ERROR));
    assert!(matches!(&updates[3], WorkerOutputUpdate::Truncated { dropped_bytes }
        if dropped_bytes.value() == TEST_DROPPED));
    assert!(matches!(&updates[4], WorkerOutputUpdate::Finished {
        outcome: WorkerOutcome::Exited { code }
    } if i32::from(*code) == TEST_EXIT_CODE));
    let completion = worker.wait().await;
    assert!(completion.teardown_confirmed);
    assert_eq!(
        completion.outcome.expect("wait"),
        WorkerOutcome::Exited { code: TEST_EXIT_CODE as u8 }
    );
}

#[tokio::test]
async fn contained_completion_returns_timeout_after_guest_frame_drain_expires() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (_sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, _output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_runtime(CONTAINED_TIMEOUT_WAIT),
        backend,
    )
    .expect("start");
    worker.wait_started(CONTAINED_WAIT).expect("guest started");
    let completion = tokio::time::timeout(
        CONTAINED_TIMEOUT_WAIT + agents::microvm::task_protocol::FRAME_DRAIN + CONTAINED_WAIT,
        worker.wait(),
    )
    .await
    .expect("frame drain deadline");
    assert!(completion.teardown_confirmed);
    assert!(matches!(
        completion.outcome,
        Err(shared_errors::WorkerProcessWaitError { error, .. })
            if matches!(*error, WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::GuestTaskTimedOut,
            }))
    ));
}

#[tokio::test]
async fn contained_completion_accepts_timeout_frame_during_guest_frame_drain() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (backend, _, _, _) = protocol_backend_with_terminal(
        None,
        None,
        None,
        clean_contained_report(),
        GUEST_TIMEOUT_FRAME,
        Some(CONTAINED_DRAIN_EVENT_DELAY),
    );
    let (worker, _output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_runtime(CONTAINED_TIMEOUT_WAIT),
        backend,
    )
    .expect("start");
    worker.wait_started(CONTAINED_WAIT).expect("guest started");
    let completion =
        tokio::time::timeout(CONTAINED_WAIT, worker.wait()).await.expect("timeout frame deadline");
    assert!(completion.teardown_confirmed);
    assert!(matches!(
        completion.outcome,
        Err(shared_errors::WorkerProcessWaitError { error, .. })
            if matches!(*error, WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::GuestTaskTimedOut,
            }))
    ));
}

#[tokio::test]
async fn contained_completion_accepts_exit_during_guest_frame_drain() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (backend, _, _, _) = protocol_backend_with_terminal(
        None,
        None,
        None,
        clean_contained_report(),
        &GUEST_EXIT_WITH_RESIDUE,
        Some(CONTAINED_DRAIN_EVENT_DELAY),
    );
    let (worker, _output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_runtime(CONTAINED_TIMEOUT_WAIT),
        backend,
    )
    .expect("start");
    worker.wait_started(CONTAINED_WAIT).expect("guest started");
    let completion =
        tokio::time::timeout(CONTAINED_WAIT, worker.wait()).await.expect("exit frame deadline");
    assert!(completion.teardown_confirmed);
    assert_eq!(
        completion.outcome.expect("exit"),
        WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }
    );
}

#[tokio::test]
async fn contained_completion_refuses_output_expansion_beyond_profile_updates() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    sender
        .send(SessionEvent::Stdout {
            sequence: FIRST_EVENT_SEQUENCE,
            bytes: EventBytes::try_from(
                vec![b'\xff'; shared_types::remote_workers::MAX_WORKER_OUTPUT_CHUNK_BYTES],
            )
            .expect("guest output"),
        })
        .await
        .expect("send output");
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_output_updates(CONTAINED_RUNTIME, CONTAINED_WAIT, 3),
        backend,
    )
    .expect("start");
    let completion =
        tokio::time::timeout(CONTAINED_WAIT, worker.wait()).await.expect("bounded completion");
    assert!(completion.teardown_confirmed);
    assert!(matches!(
        completion.outcome,
        Err(shared_errors::WorkerProcessWaitError { error, .. })
            if matches!(*error, WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            }))
    ));
    assert!(matches!(output.try_recv(), Ok(WorkerOutputUpdate::Chunk { .. })));
    assert!(matches!(output.try_recv(), Ok(WorkerOutputUpdate::Chunk { .. })));
    assert!(output.try_recv().is_err());
}

#[tokio::test]
async fn empty_frame_limit_evidence_reaches_contained_worker_output() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    sender
        .send(SessionEvent::OutputFrameLimitExceeded { sequence: FIRST_EVENT_SEQUENCE })
        .await
        .expect("send frame limit");
    sender
        .send(SessionEvent::Exited {
            sequence: EXIT_EVENT_SEQUENCE,
            outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
        })
        .await
        .expect("send exit");
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    assert!(matches!(output.recv().await, Some(WorkerOutputUpdate::FrameLimitExceeded {})));
    assert!(matches!(output.recv().await, Some(WorkerOutputUpdate::Finished { .. })));
    assert_eq!(
        worker.wait().await.outcome.expect("wait"),
        WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }
    );
}

#[tokio::test]
async fn fake_setsid_descendant_blocks_release_until_vm_stop() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    sender
        .send(SessionEvent::Exited { sequence: 1, outcome: GuestExit::Code { code: 0 } })
        .await
        .expect("send exit");
    let gate = Arc::new(Notify::new());
    let mut command = Command::new(DESCENDANT_COMMAND);
    command.arg(DESCENDANT_SECONDS);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let descendant =
        Arc::new(FakeDescendant { child: Mutex::new(command.spawn().expect("setsid descendant")) });
    let stopping = Arc::new(AtomicBool::new(false));
    let backend: Arc<dyn ContainedWorkerBackend> = Arc::new(FakeContainedBackend {
        available: true,
        started: Arc::new(AtomicBool::new(false)),
        session: Mutex::new(Some(FakeContainedSession {
            events,
            acknowledged: Arc::new(AtomicBool::new(false)),
            stopping: Arc::clone(&stopping),
            stop_gate: Some(Arc::clone(&gate)),
            report: clean_contained_report(),
            panic_on_event: false,
            hang_ack: false,
            descendant: Some(Arc::clone(&descendant)),
        })),
        forced: Arc::new(AtomicBool::new(false)),
    });
    let (worker, mut output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    tokio::time::timeout(CONTAINED_WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stop entered");
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Active);
    assert!(descendant.running());
    assert!(output.try_recv().is_err());
    gate.notify_one();
    assert!(matches!(output.recv().await, Some(WorkerOutputUpdate::Finished { .. })));
    assert_eq!(worker.wait().await.outcome.expect("wait"), WorkerOutcome::Exited { code: 0 });
    assert!(!descendant.running());
}

#[tokio::test]
async fn fake_teardown_residue_quarantines() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    sender
        .send(SessionEvent::Exited { sequence: 1, outcome: GuestExit::Code { code: 0 } })
        .await
        .expect("send exit");
    let mut report = clean_contained_report();
    report.guest_stopped = false;
    report.residue.push(TeardownResidue {
        kind: ResidueKind::VmProcess,
        identifier: session_id().as_str().to_owned(),
    });
    let (backend, _, _, _) = contained_backend(true, events, report, None, false);
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    let completion = worker.wait().await;
    assert!(!completion.teardown_confirmed);
    let error = completion.outcome.expect_err("teardown refused");
    assert!(matches!(*error.error, WorkerError::Operation(Error::MicroVmTeardown { .. })));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Quarantined);
}

#[tokio::test]
async fn protocol_backend_requires_ack_before_execution() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let gate = Arc::new(Notify::new());
    let (backend, acknowledging, executing, _) =
        protocol_backend(Some(Arc::clone(&gate)), None, None, clean_contained_report());
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start protocol task");
    tokio::time::timeout(CONTAINED_WAIT, async {
        while !acknowledging.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("acknowledgement entered");
    assert!(!executing.load(Ordering::Acquire));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Active);
    gate.notify_one();
    worker.wait_started(CONTAINED_WAIT).expect("guest acknowledgement");
    assert_eq!(
        worker.wait().await.outcome.expect("protocol worker"),
        WorkerOutcome::Exited { code: 0 }
    );
    assert!(executing.load(Ordering::Acquire));
    let mut invalid = Cursor::new(guest_frame(b"NOPE"));
    assert!(matches!(
        GuestTaskProtocol::new().acknowledge(&mut invalid),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

#[tokio::test]
async fn protocol_backend_setsid_descendant_blocks_release_until_vm_stop() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let mut command = Command::new(DESCENDANT_COMMAND);
    command.arg(DESCENDANT_SECONDS);
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let descendant =
        Arc::new(FakeDescendant { child: Mutex::new(command.spawn().expect("setsid descendant")) });
    let gate = Arc::new(Notify::new());
    let (backend, _, _, stopping) = protocol_backend(
        None,
        Some(Arc::clone(&gate)),
        Some(Arc::clone(&descendant)),
        clean_contained_report(),
    );
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start protocol task");
    tokio::time::timeout(CONTAINED_WAIT, async {
        while !stopping.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stop entered");
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Active);
    assert!(descendant.running());
    gate.notify_one();
    assert_eq!(
        worker.wait().await.outcome.expect("protocol worker"),
        WorkerOutcome::Exited { code: 0 }
    );
    assert!(!descendant.running());
}

#[tokio::test]
async fn uncertain_native_stop_quarantines_lease() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let mut report = clean_contained_report();
    report.guest_stopped = false;
    report.residue.push(TeardownResidue {
        kind: ResidueKind::VmProcess,
        identifier: session_id().as_str().to_owned(),
    });
    let (backend, _, _, _) = protocol_backend(None, None, None, report);
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start protocol task");
    let error = worker.wait().await.outcome.expect_err("uncertain stop");
    assert!(matches!(*error.error, WorkerError::Operation(Error::MicroVmTeardown { .. })));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Quarantined);
}

#[tokio::test]
async fn session_panic_quarantines_before_permit_drop() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (_sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, true);
    let (worker, _output) = start_owned_contained_worker(
        Arc::clone(&service),
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    let error = worker.wait().await.outcome.expect_err("session panic");
    assert!(matches!(*error.error, WorkerError::JoinFailed));
    let leases = service.snapshot().expect("leases");
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].status, LeaseStatus::Quarantined);
}

#[tokio::test]
async fn egress_denial_does_not_abort_guest_task() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    sender
        .send(SessionEvent::EgressDenied {
            sequence: FIRST_EVENT_SEQUENCE,
            host: EgressHost::try_from(TEST_EGRESS_HOST.to_owned()).expect("egress host"),
            reason: EgressDenyReason::HostNotAllowed,
        })
        .await
        .expect("send denial");
    sender
        .send(SessionEvent::Exited {
            sequence: EXIT_EVENT_SEQUENCE,
            outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
        })
        .await
        .expect("send exit");
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    assert!(matches!(output.recv().await, Some(WorkerOutputUpdate::Finished { .. })));
    assert_eq!(
        worker.wait().await.outcome.expect("wait"),
        WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }
    );
}

#[tokio::test]
async fn non_utf8_guest_output_is_lossy() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = tokio::sync::mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    sender
        .send(SessionEvent::Stdout {
            sequence: FIRST_EVENT_SEQUENCE,
            bytes: EventBytes::try_from(TEST_INVALID_OUTPUT.to_vec()).expect("output bytes"),
        })
        .await
        .expect("send output");
    sender
        .send(SessionEvent::Exited {
            sequence: EXIT_EVENT_SEQUENCE,
            outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
        })
        .await
        .expect("send exit");
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("start");
    assert!(matches!(output.recv().await,
        Some(WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text })
            if text.as_str() == TEST_LOSSY_OUTPUT));
    assert!(matches!(output.recv().await, Some(WorkerOutputUpdate::Finished { .. })));
    assert_eq!(
        worker.wait().await.outcome.expect("wait"),
        WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }
    );
}

#[test]
fn outside_worktree_hardlink_refused() {
    let fixture = Fixture::new(None);
    let outside = fixture._root.path().join("outside");
    fs::write(&outside, b"outside").expect("outside file");
    fs::hard_link(&outside, fixture.worktree.canonical_path.join("linked"))
        .expect("outside hardlink");
    let checkout = fixture._root.path().join("checkout");
    let result = agents::microvm::share::WorktreeShare::prepare(
        &fixture.worktree,
        &checkout,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
    );
    assert!(matches!(
        result,
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::Preflight
                && cause.operation == HostOperation::Scan
                && cause.predicate == HostPredicate::SingleLink
    ));
}

#[test]
fn native_worker_mount_refuses_outside_hardlink() {
    let fixture = Fixture::new(None);
    let worktree = &fixture.worktree.canonical_path;
    let held = fs::File::open(worktree).expect("held worktree");
    let common = fixture._root.path().join("checkout");
    assert!(validate_worker_mount(&held, worktree, &common, FENCE).is_ok());
    let outside = fixture._root.path().join("outside-mount");
    fs::write(&outside, b"outside").expect("outside file");
    fs::hard_link(&outside, worktree.join("linked-mount")).expect("outside hardlink");
    assert!(matches!(
        validate_worker_mount(&held, worktree, &common, FENCE),
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::Mount
                && cause.operation == HostOperation::Scan
                && cause.predicate == HostPredicate::SingleLink
    ));
}

#[tokio::test]
async fn native_worker_event_burst_retains_exit() {
    const _: () = assert!(WORKER_EVENT_BURST > WORKER_EVENT_QUEUE_CAPACITY);
    let (sender, mut receiver) = tokio::sync::mpsc::channel(WORKER_EVENT_QUEUE_CAPACITY);
    let reader = std::thread::spawn(move || {
        let mut emitted = 0;
        forward_worker_events(
            || {
                emitted += 1;
                let sequence = u64::try_from(emitted).expect("event sequence");
                if emitted <= WORKER_EVENT_BURST {
                    Ok((
                        SessionEvent::Stdout {
                            sequence,
                            bytes: EventBytes::try_from(vec![b'x']).expect("output bytes"),
                        },
                        false,
                    ))
                } else {
                    Ok((
                        SessionEvent::Exited {
                            sequence,
                            outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
                        },
                        false,
                    ))
                }
            },
            || Ok(()),
            || Ok(()),
            sender,
        );
    });
    let mut received = 0;
    while let Some(event) = receiver.recv().await {
        let event = event.expect("event");
        received += 1;
        if matches!(event, SessionEvent::Exited { .. }) {
            break;
        }
    }
    reader.join().expect("reader");
    assert_eq!(received, WORKER_EVENT_BURST + 1);
}

#[tokio::test]
async fn native_worker_rejects_terminal_before_guest_channel_close() {
    let (sender, mut receiver) = tokio::sync::mpsc::channel(WORKER_EVENT_QUEUE_CAPACITY);
    let reader = std::thread::spawn(move || {
        forward_worker_events(
            || {
                Ok((
                    SessionEvent::Exited {
                        sequence: 1,
                        outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
                    },
                    false,
                ))
            },
            || {
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Stream,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })
            },
            || Ok(()),
            sender,
        );
    });
    assert!(matches!(
        receiver.recv().await,
        Some(Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        }))
    ));
    assert!(receiver.recv().await.is_none());
    reader.join().expect("reader");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Artifact,
    PendingPreflight,
    RetryCli,
    RefuseCli,
    Host,
    Sandbox,
    Preparing,
    WorktreeMovedBeforeLaunch,
    Launch,
    HandshakeNonce,
    HandshakeSession,
    PendingBooting,
    SlowLaunch,
    SlowStdin,
    SlowMcp,
    SlowGuestMcp,
    BlockingMcp,
    BadProfileAck,
    StaleProfileAck,
    NoRevokeReply,
    NoInstallReply,
    BadInstallAckNoRevokeReply,
    Identity,
    MeasuredIdentityHandshake,
    PendingLaunch,
    MountHardlink,
    MountSwapped,
    MountMatching,
    MountMissing,
    MountCleanupRefusal,
    MountCleanupTimeout,
    MountCleanupCancellation,
    MalformedGuestTiming,
    HostIoMismatch,
    GuestIoProtocol,
    GuestIoTimeout,
    TransportClose,
    ExitProof,
}

enum RestoreCacheChange {
    Evict(Arc<AgentEnvironmentCache>, String),
    Corrupt(PathBuf, Vec<u8>),
    Republish(Arc<AgentEnvironmentCache>, String, PathBuf, Vec<u8>),
}

type LateRestoreChange = Arc<Mutex<Option<(PathBuf, Vec<u8>)>>>;

struct FakeBackend {
    log: Log,
    failure: Option<Failure>,
    change_before_restore: Arc<Mutex<Option<RestoreCacheChange>>>,
    change_after_restore: LateRestoreChange,
    stop_fails: Arc<AtomicBool>,
    console_fails: Arc<AtomicBool>,
    in_process_vm_active: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
    probe_lost: Arc<AtomicBool>,
    defer_exit_monitor: Arc<AtomicBool>,
    exit_notify: Arc<Notify>,
    launch_gate: Arc<(Mutex<bool>, Condvar)>,
    worktree_path: PathBuf,
    checkout_path: PathBuf,
    mounted_root: Arc<Mutex<Option<MountReport>>>,
    mounted_path: Arc<Mutex<Option<PathBuf>>>,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    doorbell_reply: Arc<Mutex<Vec<u8>>>,
    measured_io_complete: Arc<Notify>,
    blocked_guest_read: Arc<AtomicBool>,
    fail_cancel_write: Arc<AtomicBool>,
}

impl SessionBackend for FakeBackend {
    fn verify_artifacts(&self, _spec: &SessionSpec) -> Result<()> {
        self.log.lock().expect("log").push("artifact");
        if self.failure == Some(Failure::PendingPreflight) {
            let (ready, signal) = &*self.launch_gate;
            let mut released = ready.lock().expect("preflight gate");
            while !*released {
                released = signal.wait(released).expect("preflight wait");
            }
        }
        self.refuse(Failure::Artifact, MicroVmStage::Artifact)
    }

    fn verify_host(&self, _spec: &SessionSpec) -> Result<()> {
        self.log.lock().expect("log").push("host");
        self.refuse(Failure::Host, MicroVmStage::Preflight)
    }

    fn verify_sandbox(&self, _spec: &SessionSpec) -> Result<()> {
        self.log.lock().expect("log").push("sandbox");
        if let Some(change) = self.change_before_restore.lock().expect("cache change").take() {
            match change {
                RestoreCacheChange::Evict(cache, key) => cache.rebuild(&key)?,
                RestoreCacheChange::Corrupt(path, bytes) => {
                    fs::write(path, bytes).expect("change published image");
                }
                RestoreCacheChange::Republish(cache, key, path, bytes) => {
                    fs::write(&path, bytes).expect("write replacement image");
                    cache.publish(&key, &path)?;
                }
            }
        }
        self.refuse(Failure::Sandbox, MicroVmStage::Preflight)
    }

    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &agents::microvm::share::WorktreeShare,
        scratch: &agents::microvm::overlay::ScratchLayer,
    ) -> Result<BackendHandle> {
        self.log.lock().expect("log").push("launch");
        if let Some((path, bytes)) = self.change_after_restore.lock().expect("late change").take() {
            fs::write(path, bytes).expect("change published image after restore");
            spec.prepare_device_plan_for_test(share, scratch)?;
        }
        if self.failure == Some(Failure::PendingLaunch) {
            let (ready, signal) = &*self.launch_gate;
            let mut released = ready.lock().expect("launch gate");
            while !*released {
                released = signal.wait(released).expect("launch wait");
            }
        }
        if self.failure == Some(Failure::SlowLaunch) {
            std::thread::sleep(Duration::from_millis(150));
        }
        if self.failure == Some(Failure::MountHardlink) {
            fs::hard_link(
                self.checkout_path.join(MOUNT_OUTSIDE_FILE),
                self.worktree_path.join(MOUNT_LINK),
            )
            .expect("mount hardlink");
        }
        if self.failure == Some(Failure::MountSwapped) {
            let moved = self.worktree_path.with_extension("held");
            let attached = self.worktree_path.with_extension("attached");
            fs::rename(&self.worktree_path, &moved).expect("move held worktree");
            fs::create_dir(&self.worktree_path).expect("replacement share");
            *self.mounted_root.lock().expect("mounted root") = Some(MountReport {
                mount_point: SHARE_MOUNT_POINT.to_owned(),
                filesystem: SHARE_FILESYSTEM.to_owned(),
                tag: SHARE_TAG.to_owned(),
                challenge: String::new(),
            });
            fs::rename(&self.worktree_path, &attached).expect("retain attached share");
            fs::write(attached.join("attached-marker"), b"attached").expect("attached marker");
            fs::rename(&moved, &self.worktree_path).expect("restore held worktree");
            *self.mounted_path.lock().expect("mounted path") = Some(attached);
        }
        if matches!(
            self.failure,
            Some(
                Failure::MountMatching
                    | Failure::MountCleanupRefusal
                    | Failure::MountCleanupTimeout
                    | Failure::MountCleanupCancellation
            )
        ) {
            share.mount_identity()?;
            *self.mounted_root.lock().expect("mounted root") = Some(MountReport {
                mount_point: SHARE_MOUNT_POINT.to_owned(),
                filesystem: SHARE_FILESYSTEM.to_owned(),
                tag: SHARE_TAG.to_owned(),
                challenge: String::new(),
            });
            *self.mounted_path.lock().expect("mounted path") = Some(self.worktree_path.clone());
        }
        self.refuse(Failure::Launch, MicroVmStage::Boot)?;
        Ok(BackendHandle::from_driver(Box::new(FakeDriver {
            log: Arc::clone(&self.log),
            stop_fails: Arc::clone(&self.stop_fails),
            console_fails: Arc::clone(&self.console_fails),
            in_process_vm_active: Arc::clone(&self.in_process_vm_active),
            early_exit: Arc::clone(&self.early_exit),
            probe_lost: Arc::clone(&self.probe_lost),
            defer_exit_monitor: Arc::clone(&self.defer_exit_monitor),
            exit_notify: Arc::clone(&self.exit_notify),
            doorbell_requests: Arc::clone(&self.doorbell_requests),
            doorbell_reply: Arc::clone(&self.doorbell_reply),
            measured_io_complete: Arc::clone(&self.measured_io_complete),
            blocked_guest_read: Arc::clone(&self.blocked_guest_read),
            fail_cancel_write: Arc::clone(&self.fail_cancel_write),
            failure: self.failure,
            worktree_path: self.worktree_path.clone(),
            identity: matches!(
                self.failure,
                Some(Failure::Identity | Failure::MeasuredIdentityHandshake)
            ),
            binding: if matches!(
                self.failure,
                Some(
                    Failure::MountSwapped
                        | Failure::MountMatching
                        | Failure::MountMissing
                        | Failure::MountCleanupRefusal
                        | Failure::MountCleanupTimeout
                        | Failure::MountCleanupCancellation
                )
            ) {
                ShareBinding::GuestAttestation
            } else {
                ShareBinding::HeldDescriptor
            },
        })))
    }

    fn recover(&self, record: &MicroVmRecord, _attempt: RunAttempt) -> Result<TeardownReport> {
        self.log.lock().expect("log").push("recover");
        Err(Error::MicroVmTeardown {
            session_id: record.session.session_id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::VmProcess,
                identifier: record.session.session_id.as_str().to_owned(),
            }],
        })
    }
}

impl FakeBackend {
    fn refuse(&self, failure: Failure, stage: MicroVmStage) -> Result<()> {
        if self.failure == Some(failure) {
            Err(Error::MicroVmRefused { stage, reason: MicroVmRefusal::InsufficientIsolation })
        } else {
            Ok(())
        }
    }
}

struct FakeDriver {
    log: Log,
    stop_fails: Arc<AtomicBool>,
    console_fails: Arc<AtomicBool>,
    in_process_vm_active: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
    probe_lost: Arc<AtomicBool>,
    defer_exit_monitor: Arc<AtomicBool>,
    exit_notify: Arc<Notify>,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    doorbell_reply: Arc<Mutex<Vec<u8>>>,
    measured_io_complete: Arc<Notify>,
    blocked_guest_read: Arc<AtomicBool>,
    fail_cancel_write: Arc<AtomicBool>,
    failure: Option<Failure>,
    worktree_path: PathBuf,
    identity: bool,
    binding: ShareBinding,
}

impl BackendDriver for FakeDriver {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        if self.console_fails.load(Ordering::Acquire) {
            return Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: session_id(),
                cause: None,
            });
        }
        Ok(Some(b"guest startup console".to_vec()))
    }

    fn in_process_vm_active(&self) -> Result<bool> {
        Ok(self.in_process_vm_active.load(Ordering::Acquire))
    }

    fn probe_liveness(&self) -> Result<bool> {
        Ok(!self.early_exit.load(Ordering::Acquire) && !self.probe_lost.load(Ordering::Acquire))
    }

    fn share_binding(&self) -> ShareBinding {
        self.binding
    }

    fn recovery_identity(&self) -> Result<Option<String>> {
        if self.identity { Ok(Some("fake-proven-process-identity".to_owned())) } else { Ok(None) }
    }

    fn stop(&self, _grace: Duration) -> Result<GuestExit> {
        self.log.lock().expect("log").push("backend_stop");
        if self.stop_fails.load(Ordering::Acquire) {
            Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stop,
                session_id: session_id(),
                cause: None,
            })
        } else {
            Ok(GuestExit::Code { code: 0 })
        }
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            while !self.early_exit.load(Ordering::Acquire)
                || self.defer_exit_monitor.load(Ordering::Acquire)
            {
                self.exit_notify.notified().await;
            }
            Ok(GuestExit::Code { code: 0 })
        })
    }

    fn connect_vsock(&self, _port: u32) -> Result<Box<dyn VmStream>> {
        let mut log = self.log.lock().expect("log");
        let attempts = log.iter().filter(|entry| **entry == "cli_connect").count();
        let enabled = log.contains(&"enable_cli_refusal");
        log.push("cli_connect");
        drop(log);
        if enabled && self.failure == Some(Failure::RetryCli) && attempts == 0 {
            return Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: session_id(),
                cause: None,
            });
        }
        Ok(Box::new(FakeDoorbellStream {
            reply: Cursor::new(self.doorbell_reply.lock().expect("guest reply").clone()),
            log: Arc::clone(&self.log),
            requests: Arc::clone(&self.doorbell_requests),
            measured_io_complete: Arc::clone(&self.measured_io_complete),
            blocked_guest_read: Arc::clone(&self.blocked_guest_read),
            fail_cancel_write: Arc::clone(&self.fail_cancel_write),
            failure: self.failure,
            worktree_path: self.worktree_path.clone(),
            cli_request: false,
            close_channel: std::os::unix::net::UnixStream::pair().expect("close channel"),
        }))
    }
}

struct FakeDoorbellStream {
    reply: Cursor<Vec<u8>>,
    log: Log,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    measured_io_complete: Arc<Notify>,
    blocked_guest_read: Arc<AtomicBool>,
    fail_cancel_write: Arc<AtomicBool>,
    failure: Option<Failure>,
    worktree_path: PathBuf,
    cli_request: bool,
    close_channel: (std::os::unix::net::UnixStream, std::os::unix::net::UnixStream),
}

fn measured_payload_directory(worktree: &Path) -> PathBuf {
    let directories: Vec<_> = fs::read_dir(worktree)
        .expect("worktree entries")
        .map(|entry| entry.expect("worktree entry"))
        .filter(|entry| {
            entry.file_name().to_string_lossy().starts_with(MEASURED_IO_DIRECTORY_PREFIX)
                && entry.file_type().expect("entry type").is_dir()
        })
        .map(|entry| entry.path())
        .collect();
    assert_eq!(directories.len(), 1);
    directories.into_iter().next().expect("private measurement directory")
}

fn assert_measured_payload_removed(worktree: &Path) {
    let entries: Vec<_> = fs::read_dir(worktree)
        .expect("worktree entries")
        .map(|entry| entry.expect("worktree entry"))
        .collect();
    assert!(entries.len() >= 2);
    assert!(!entries.iter().any(|entry| {
        entry.file_name().to_string_lossy().starts_with(MEASURED_IO_DIRECTORY_PREFIX)
            && entry.file_type().expect("entry type").is_dir()
    }));
}

fn assert_guest_io_requested(requests: &[Vec<u8>]) {
    let python =
        agents::microvm::task_protocol::supported_executable(Path::new(MEASURED_IO_PROGRAM))
            .expect("fixture command set");
    assert!(requests.len() >= 2);
    assert!(requests.iter().any(|request| {
        request.get(GUEST_REQUEST_PREFIX_BYTES..GUEST_REQUEST_COMMAND_INDEX)
            == Some(GUEST_REQUEST_MAGIC)
            && request.get(GUEST_REQUEST_COMMAND_INDEX) == Some(&python)
    }));
}

impl Read for FakeDoorbellStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.cli_request
            && self.reply.position() >= GUEST_ACK_FRAME_BYTES as u64
            && self.reply.position() < self.reply.get_ref().len() as u64
        {
            self.log.lock().expect("log").push("cli_output_read");
        }
        if self.blocked_guest_read.load(Ordering::Acquire)
            && self.reply.position() == self.reply.get_ref().len() as u64
        {
            std::thread::sleep(BLOCKED_GUEST_READ);
        }
        self.reply.read(bytes)
    }
}

impl Write for FakeDoorbellStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let command = bytes.get(GUEST_REQUEST_PREFIX_BYTES..GUEST_REQUEST_COMMAND_INDEX);
        self.cli_request =
            command == Some(GUEST_CLI_REQUEST_MAGIC) || command == Some(GUEST_BUNDLE_REQUEST_MAGIC);
        if self.fail_cancel_write.load(Ordering::Acquire) && bytes == b"\0\0\0\x04CAN1" {
            return Err(std::io::Error::other("cancellation send refused"));
        }
        self.requests.lock().expect("requests").push(bytes.to_vec());
        if bytes
            .windows(GUEST_FIRST_OUTPUT_SCRIPT.len())
            .any(|part| part == GUEST_FIRST_OUTPUT_SCRIPT)
        {
            let mut reply = DOORBELL_REPLY[..GUEST_ACK_FRAME_BYTES].to_vec();
            reply.extend_from_slice(&guest_frame(&[GUEST_STDOUT_KIND, b'x']));
            reply.extend_from_slice(&DOORBELL_REPLY[GUEST_ACK_FRAME_BYTES..]);
            self.reply = Cursor::new(reply);
        }
        let python =
            agents::microvm::task_protocol::supported_executable(Path::new(MEASURED_IO_PROGRAM))
                .expect("fixture command set");
        if bytes.get(GUEST_REQUEST_PREFIX_BYTES..GUEST_REQUEST_COMMAND_INDEX)
            == Some(GUEST_REQUEST_MAGIC)
            && bytes.get(GUEST_REQUEST_COMMAND_INDEX) == Some(&python)
            && bytes.windows(GUEST_IO_SCRIPT.len()).any(|part| part == GUEST_IO_SCRIPT)
        {
            let path = measured_payload_directory(&self.worktree_path).join(MEASURED_IO_FILE);
            let content = if self.failure == Some(Failure::HostIoMismatch) {
                MEASURED_IO_WRONG_BYTE
            } else {
                MEASURED_IO_BYTE
            };
            let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
            file.write_all(&vec![content; MEASURED_IO_BYTES])?;
            file.sync_all()?;
            file.set_permissions(fs::Permissions::from_mode(MEASURED_IO_MODE))?;
            self.measured_io_complete.notify_one();
            let timing = serde_json::json!({
                "write_start_ns": MEASURED_WRITE_START_NS,
                "write_end_ns": MEASURED_WRITE_END_NS,
                "read_start_ns": MEASURED_WRITE_END_NS,
                "read_end_ns": MEASURED_READ_END_NS,
                "bytes": MEASURED_IO_BYTES,
            });
            let mut reply = DOORBELL_REPLY[..GUEST_ACK_FRAME_BYTES].to_vec();
            if self.failure == Some(Failure::GuestIoProtocol) {
                reply.extend_from_slice(&GUEST_INVALID_LENGTH_FRAME);
            } else if self.failure == Some(Failure::GuestIoTimeout) {
                reply.extend_from_slice(&guest_frame(GUEST_TIMEOUT_FRAME));
            } else {
                let output = if self.failure == Some(Failure::MalformedGuestTiming) {
                    MALFORMED_IO_TIMING.to_vec()
                } else {
                    serde_json::to_vec(&timing).expect("timing JSON")
                };
                let mut payload = vec![GUEST_STDOUT_KIND];
                payload.extend_from_slice(&output);
                reply.extend_from_slice(
                    &u32::try_from(payload.len()).expect("bounded timing").to_be_bytes(),
                );
                reply.extend_from_slice(&payload);
                reply.extend_from_slice(&DOORBELL_REPLY[GUEST_ACK_FRAME_BYTES..]);
            }
            self.reply = Cursor::new(reply);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl VmStream for FakeDoorbellStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        if self.cli_request {
            let mut peer = &self.close_channel.1;
            peer.write_all(&self.reply.get_ref()[self.reply.position() as usize..])
                .expect("guest close bytes");
            peer.shutdown(std::net::Shutdown::Write).expect("guest close");
            &self.close_channel.0
        } else {
            self
        }
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(Self {
            reply: self.reply.clone(),
            log: Arc::clone(&self.log),
            requests: Arc::clone(&self.requests),
            measured_io_complete: Arc::clone(&self.measured_io_complete),
            blocked_guest_read: Arc::clone(&self.blocked_guest_read),
            fail_cancel_write: Arc::clone(&self.fail_cancel_write),
            failure: self.failure,
            worktree_path: self.worktree_path.clone(),
            cli_request: self.cli_request,
            close_channel: (self.close_channel.0.try_clone()?, self.close_channel.1.try_clone()?),
        }))
    }
}

struct FakeRecords {
    log: Log,
    failure: Option<Failure>,
    records: Arc<Mutex<Vec<MicroVmRecord>>>,
    unsettled_result: Arc<Mutex<Option<UnsettledResult>>>,
    record_result: Arc<Mutex<Option<UnsettledResult>>>,
    worktree_path: PathBuf,
    resume_record: Arc<Notify>,
}

#[derive(Clone, Copy)]
enum UnsettledResult {
    Error,
    Empty,
}

impl SessionRecords for FakeRecords {
    fn preparing(&self, record: NewMicroVmRecord) -> SessionFuture<()> {
        let log = Arc::clone(&self.log);
        let records = Arc::clone(&self.records);
        let failure = self.failure;
        let worktree_path = self.worktree_path.clone();
        Box::pin(async move {
            log.lock().expect("log").push("preparing");
            assert!(Path::new(&record.scratch_path).is_file());
            if failure == Some(Failure::Preparing) {
                return Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Preflight,
                    session_id: record.session.session_id,
                    cause: None,
                });
            }
            records.lock().expect("records").push(MicroVmRecord {
                session: record.session,
                run_fence: record.run_fence,
                sidecar_digest: record.sidecar_digest,
                process_identity: record.process_identity,
                scratch_path: record.scratch_path,
                worktree_identity: record.worktree_identity,
                created_at_ms: 0,
                updated_at_ms: 0,
                oauth_revoked_at_ms: None,
                residue: Vec::new(),
            });
            if failure == Some(Failure::WorktreeMovedBeforeLaunch) {
                fs::rename(&worktree_path, worktree_path.with_extension("moved"))
                    .expect("move worktree");
                fs::create_dir(&worktree_path).expect("replacement worktree");
            }
            Ok(())
        })
    }

    fn transition(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        let log = Arc::clone(&self.log);
        let failure = self.failure;
        let resume_record = Arc::clone(&self.resume_record);
        Box::pin(async move {
            if next == MicroVmState::Booting {
                log.lock().expect("log").push("booting");
                if failure == Some(Failure::PendingBooting) {
                    resume_record.notified().await;
                }
            }
            if next == MicroVmState::Ready {
                log.lock().expect("log").push("ready");
            }
            if next == MicroVmState::Failed {
                log.lock().expect("log").push(FAILED_STATE_LOG);
            }
            let mut records = records.lock().expect("records");
            let row = records
                .iter_mut()
                .find(|row| row.session.session_id == id)
                .expect("session record");
            assert_eq!(row.session.state, expected);
            row.session.state = next;
            Ok(())
        })
    }

    fn process_identity(&self, id: MicroVmSessionId, identity: String) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        Box::pin(async move {
            let mut records = records.lock().expect("records");
            let row = records
                .iter_mut()
                .find(|row| row.session.session_id == id)
                .expect("session record");
            row.process_identity = identity;
            Ok(())
        })
    }

    fn profile_revoked(&self, id: MicroVmSessionId) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        Box::pin(async move {
            let mut records = records.lock().expect("records");
            let row = records
                .iter_mut()
                .find(|row| row.session.session_id == id)
                .expect("session record");
            row.oauth_revoked_at_ms = Some(1);
            Ok(())
        })
    }

    fn process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        let failure = self.failure;
        Box::pin(async move {
            if failure == Some(Failure::ExitProof) {
                return Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Stop,
                    session_id: id,
                    cause: None,
                });
            }
            let mut records = records.lock().expect("records");
            let row = records
                .iter_mut()
                .find(|row| row.session.session_id == id)
                .expect("session record");
            assert_eq!(row.process_identity, expected_identity);
            assert!(matches!(row.session.state, MicroVmState::Failed | MicroVmState::Stopping));
            row.process_identity = stopped_identity;
            Ok(())
        })
    }

    fn residue(&self, id: MicroVmSessionId, items: Vec<TeardownResidue>) -> SessionFuture<()> {
        let records = Arc::clone(&self.records);
        Box::pin(async move {
            let mut records = records.lock().expect("records");
            let row =
                records.iter_mut().find(|row| row.session.session_id == id).ok_or_else(|| {
                    Error::RecordNotFound {
                        table: "microvm_sessions",
                        detail: id.as_str().to_owned(),
                    }
                })?;
            row.residue = items;
            Ok(())
        })
    }

    fn record(&self, id: MicroVmSessionId) -> SessionFuture<Option<MicroVmRecord>> {
        let records = Arc::clone(&self.records);
        let record_result = Arc::clone(&self.record_result);
        Box::pin(async move {
            match *record_result.lock().expect("record result") {
                Some(UnsettledResult::Error) => Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Reconcile,
                    session_id: id,
                    cause: None,
                }),
                Some(UnsettledResult::Empty) => Ok(None),
                None => Ok(records
                    .lock()
                    .expect("records")
                    .iter()
                    .find(|row| row.session.session_id == id)
                    .cloned()),
            }
        })
    }

    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>> {
        let records = Arc::clone(&self.records);
        let unsettled_result = Arc::clone(&self.unsettled_result);
        Box::pin(async move {
            match *unsettled_result.lock().expect("unsettled result") {
                Some(UnsettledResult::Error) => Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Reconcile,
                    session_id: session_id(),
                    cause: None,
                }),
                Some(UnsettledResult::Empty) => Ok(Vec::new()),
                None => Ok(records.lock().expect("records").clone()),
            }
        })
    }
}

struct FakeGateway {
    log: Log,
    request_failure: bool,
    expected_account: Option<shared_types::account_registry::AccountId>,
}

const SETUP_ALLOWED_HOST: &str = "registry.npmjs.org";
const REFRESH_REQUEST_URL: &str = "https://auth.openai.com/oauth/token";
const REAL_GATEWAY_FAILURE_URL: &str = "https://registry.npmjs.org/fail";
const REAL_GATEWAY_SUCCESS_URL: &str = "https://registry.npmjs.org/ok";
const REAL_GATEWAY_PUBLIC_ADDRESS: &str = "8.8.8.8";
const REAL_GATEWAY_UNAVAILABLE_STATUS: u16 = 503;
const REAL_GATEWAY_REPLY_COUNT: usize = 1;
const REAL_GATEWAY_DECISION_COUNT: usize = 2;

#[derive(Clone, Copy)]
enum GatewayFailureMode {
    Execute,
    Timeout,
}

#[derive(Clone)]
struct RealGatewayResolver;

impl Resolver for RealGatewayResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        Ok(vec![REAL_GATEWAY_PUBLIC_ADDRESS.parse().expect("public address")])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

struct SelectiveHttpTransport {
    mode: GatewayFailureMode,
    started: Arc<Notify>,
}

impl HttpTransport for SelectiveHttpTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            if request.url == REAL_GATEWAY_FAILURE_URL {
                self.started.notify_one();
                match self.mode {
                    GatewayFailureMode::Execute => Err(Error::MicroVmRefused {
                        stage: MicroVmStage::Egress,
                        reason: MicroVmRefusal::EgressDenied,
                    }),
                    GatewayFailureMode::Timeout => std::future::pending().await,
                }
            } else {
                Ok(HttpResponse {
                    status: TEST_EGRESS_OK_STATUS,
                    location: None,
                    body: EgressBody::Complete(b"ok".to_vec()),
                })
            }
        })
    }
}

struct CapturingGateway {
    inner: ProviderSessionGateway,
    capability: Arc<Mutex<Vec<u8>>>,
}

impl SessionGateway for CapturingGateway {
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        let capability = self.inner.issue(session, nonce, revision, account_id)?;
        *self.capability.lock().expect("capability") = capability.clone();
        Ok(capability)
    }

    fn revoke(&self, session: &MicroVmSessionId) -> Result<()> {
        self.inner.revoke(session)
    }

    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        self.inner.request(session, nonce, revision, request)
    }
}

struct PendingGateway {
    started: Arc<Notify>,
}

struct RefreshFailureGateway;

impl SessionGateway for RefreshFailureGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        _account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        Ok(b"refresh capability".to_vec())
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        _request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async {
            Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
        })
    }
}

struct SaturatedRefreshGateway {
    filler: FakeGateway,
}

impl SessionGateway for SaturatedRefreshGateway {
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        self.filler.issue(session, nonce, revision, account_id)
    }

    fn revoke(&self, session: &MicroVmSessionId) -> Result<()> {
        self.filler.revoke(session)
    }

    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        if request.url == REFRESH_REQUEST_URL {
            Box::pin(async {
                Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
            })
        } else {
            self.filler.request(session, nonce, revision, request)
        }
    }
}

impl SessionGateway for PendingGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        _account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>> {
        Ok(b"pending capability".to_vec())
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        _request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        let started = Arc::clone(&self.started);
        Box::pin(async move {
            started.notify_one();
            std::future::pending::<Result<GatewayEgressOutcome>>().await
        })
    }
}

impl SessionGateway for FakeGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>> {
        assert_eq!(account_id, self.expected_account.as_ref());
        self.log.lock().expect("log").push("issue");
        Ok(b"fake capability".to_vec())
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        self.log.lock().expect("log").push("revoke");
        Ok(())
    }

    fn switch_policy(
        &self,
        _session: &MicroVmSessionId,
        _repository_id: &str,
        setup_hosts: &[String],
        _agent_hosts: &[String],
        credentials_enabled: bool,
    ) -> Result<()> {
        if !credentials_enabled && !setup_hosts.is_empty() {
            assert_eq!(setup_hosts, &[SETUP_ALLOWED_HOST.to_owned()]);
        }
        let phase = if credentials_enabled { "agent_policy" } else { "setup_policy" };
        self.log.lock().expect("log").push(phase);
        Ok(())
    }

    fn request(
        &self,
        session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
            if self.request_failure {
                return Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Egress,
                    session_id: session,
                    cause: None,
                });
            }
            let allowed =
                request.url == "https://allowed.example.test/" || request.url == LARGE_EGRESS_URL;
            let host = if allowed { "allowed.example.test" } else { "denied.example.test" };
            let verdict = if allowed {
                GatewayEgressVerdict::Allowed {
                    status: TEST_EGRESS_OK_STATUS,
                    elapsed_ms: TEST_EGRESS_ELAPSED_MS,
                }
            } else {
                GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
            };
            let response = if allowed {
                Ok(GatewayEgressResponse {
                    status: 200,
                    body: GatewayEgressBody::Complete(if request.url == LARGE_EGRESS_URL {
                        vec![b'X'; LARGE_EGRESS_BYTES]
                    } else {
                        b"ok".to_vec()
                    }),
                })
            } else {
                Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Egress,
                    reason: MicroVmRefusal::EgressDenied,
                })
            };
            Ok(GatewayEgressOutcome {
                decisions: vec![GatewayEgressDecision {
                    host: EgressHost::try_from(host.to_owned()).expect("host"),
                    verdict,
                }],
                response,
            })
        })
    }
}

struct SlowCompleteGateway {
    inner: FakeGateway,
    started: Arc<Notify>,
}

struct TimedOutGateway {
    inner: FakeGateway,
}

impl SessionGateway for TimedOutGateway {
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>> {
        self.inner.issue(session, nonce, revision, account_id)
    }

    fn revoke(&self, session: &MicroVmSessionId) -> Result<()> {
        self.inner.revoke(session)
    }

    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
            match tokio::time::timeout(TEST_GATEWAY_TIMEOUT, std::future::pending::<()>()).await {
                Ok(()) => self.inner.request(session, nonce, revision, request).await,
                Err(_) => Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Egress,
                    session_id: session,
                    cause: None,
                }),
            }
        })
    }
}

impl SessionGateway for SlowCompleteGateway {
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>> {
        self.inner.issue(session, nonce, revision, account_id)
    }

    fn revoke(&self, session: &MicroVmSessionId) -> Result<()> {
        self.inner.revoke(session)
    }

    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
            self.started.notify_one();
            tokio::time::sleep(SLOW_EGRESS_CHUNK_INTERVAL).await;
            tokio::time::sleep(SLOW_EGRESS_CHUNK_INTERVAL).await;
            self.inner.request(session, nonce, revision, request).await
        })
    }
}

struct StreamingGateway {
    streams: Mutex<VecDeque<GatewayStream>>,
}

impl SessionGateway for StreamingGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        _account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>> {
        Ok(b"stream capability".to_vec())
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
            let body = if request.url == "https://allowed.example.test/" {
                GatewayEgressBody::Complete(b"ok".to_vec())
            } else {
                let stream =
                    self.streams.lock().expect("stream lock").pop_front().expect("stream receiver");
                GatewayEgressBody::Streaming(stream)
            };
            Ok(GatewayEgressOutcome {
                decisions: vec![GatewayEgressDecision {
                    host: EgressHost::try_from("allowed.example.test".to_owned())?,
                    verdict: GatewayEgressVerdict::Allowed {
                        status: TEST_EGRESS_OK_STATUS,
                        elapsed_ms: TEST_EGRESS_ELAPSED_MS,
                    },
                }],
                response: Ok(GatewayEgressResponse { status: 200, body }),
            })
        })
    }
}

struct FakeTransport {
    log: Log,
    stream_failed: Arc<AtomicBool>,
    egress_write_blocked: Arc<AtomicBool>,
    failure: Option<Failure>,
    stream_frames: usize,
    empty_frame_channels: Vec<GuestChannel>,
    egress_payloads: Vec<Vec<u8>>,
    trailing_frames: Vec<(GuestChannel, Vec<u8>)>,
    egress_replies: EgressReplies,
    frames: Arc<Mutex<VecDeque<GuestFrame>>>,
    frames_drained: Arc<Notify>,
    frames_available: Arc<Notify>,
    ready_empty_frames: Arc<AtomicBool>,
    ready_sequence: Arc<AtomicU64>,
    guest_nonce: Arc<Mutex<Option<[u8; HOST_NONCE_BYTES]>>>,
    guest_session_id: Mutex<Option<MicroVmSessionId>>,
    profile_frames: Arc<Mutex<Vec<Vec<u8>>>>,
    mcp_hellos: Arc<Mutex<Vec<Vec<u8>>>>,
    mounted_root: Arc<Mutex<Option<MountReport>>>,
    mounted_path: Arc<Mutex<Option<PathBuf>>>,
    exchange_active: Arc<AtomicBool>,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    stdin_closes: Arc<Mutex<Vec<usize>>>,
}

fn guest_mcp_reply(frame: &GuestFrame, payload: Vec<u8>) -> Result<GuestFrame> {
    GuestFrame::new(
        agents::microvm::protocol::GuestChannel::Control,
        frame.session_id().clone(),
        *frame.nonce(),
        frame.sequence() + GUEST_REPLY_SEQUENCE_STEP,
        payload,
        agents::microvm::protocol::FrameLimits::default(),
    )
}

impl GuestTransport for FakeTransport {
    fn handshake(
        &self,
        _backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        _mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake> {
        self.log.lock().expect("log").push("handshake");
        *self.guest_nonce.lock().expect("guest nonce") = Some(*nonce);
        *self.guest_session_id.lock().expect("guest session") =
            Some(description.session_id.clone());
        let mut mount_root = self.mounted_root.lock().expect("mounted root").clone();
        if let Some(report) = mount_root.as_mut()
            && let Some(path) = self.mounted_path.lock().expect("mounted path").as_ref()
        {
            let name = format!(
                ".gitvane-share-{}",
                nonce.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
            );
            if let Ok(bytes) = fs::read(path.join(name)) {
                report.challenge = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            }
            if matches!(
                self.failure,
                Some(
                    Failure::MountCleanupRefusal
                        | Failure::MountCleanupTimeout
                        | Failure::MountCleanupCancellation
                )
            ) {
                let challenge = path.join(format!(
                    ".gitvane-share-{}",
                    nonce.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
                ));
                fs::remove_file(&challenge).expect("replace challenge file");
                fs::create_dir(&challenge).expect("replace challenge with directory");
                self.log.lock().expect("log").push("challenge_replaced");
            }
        }
        if self.failure == Some(Failure::MountCleanupCancellation) {
            std::thread::sleep(Duration::from_millis(150));
        }
        if self.failure == Some(Failure::MountCleanupTimeout) {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            });
        }
        if self.failure == Some(Failure::MountCleanupRefusal)
            && let Some(report) = mount_root.as_mut()
        {
            report.challenge.clear();
        }
        let mut accepted = GuestHandshake {
            version: PROTOCOL_VERSION,
            session_id: description.session_id.clone(),
            nonce: nonce.to_vec(),
            manifest_digest: MANIFEST_DIGEST.to_owned(),
            mount_root,
        };
        if matches!(
            self.failure,
            Some(Failure::HandshakeNonce | Failure::MeasuredIdentityHandshake)
        ) {
            accepted.nonce[0] ^= 1;
        }
        if self.failure == Some(Failure::HandshakeSession) {
            accepted.session_id = MicroVmSessionId::try_from("b".repeat(SESSION_ID_HEX_BYTES))
                .expect("other session");
        }
        for index in 0..self.stream_frames {
            let frame = GuestFrame::new(
                agents::microvm::protocol::GuestChannel::Stdio(
                    agents::microvm::protocol::StdioChannel::Stdout,
                ),
                description.session_id.clone(),
                *nonce,
                (index + 1) as u64,
                vec![index as u8; STREAM_FRAME_BYTES],
                agents::microvm::protocol::FrameLimits::default(),
            )
            .expect("output frame");
            self.frames.lock().expect("frames").push_back(frame);
        }
        for (index, channel) in self.empty_frame_channels.iter().enumerate() {
            let frame = GuestFrame::new(
                *channel,
                description.session_id.clone(),
                *nonce,
                (self.stream_frames + index + 1) as u64,
                Vec::new(),
                agents::microvm::protocol::FrameLimits::default(),
            )
            .expect("empty output frame");
            self.frames.lock().expect("frames").push_back(frame);
        }
        for (index, payload) in self.egress_payloads.iter().enumerate() {
            let frame = GuestFrame::new(
                GuestChannel::Egress,
                description.session_id.clone(),
                *nonce,
                (self.empty_frame_channels.len() + index + 1) as u64,
                payload.clone(),
                agents::microvm::protocol::FrameLimits::default(),
            )
            .expect("egress frame");
            self.frames.lock().expect("frames").push_back(frame);
        }
        for (index, (channel, payload)) in self.trailing_frames.iter().enumerate() {
            let frame = GuestFrame::new(
                *channel,
                description.session_id.clone(),
                *nonce,
                (self.empty_frame_channels.len() + self.egress_payloads.len() + index + 1) as u64,
                payload.clone(),
                agents::microvm::protocol::FrameLimits::default(),
            )
            .expect("trailing frame");
            self.frames.lock().expect("frames").push_back(frame);
        }
        Ok(accepted)
    }

    fn send(&self, frame: GuestFrame) -> Result<()> {
        if frame.channel() == GuestChannel::Egress {
            while self.egress_write_blocked.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if self.stream_failed.load(Ordering::Acquire) {
            return Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: frame.session_id().clone(),
                cause: None,
            });
        }
        if frame.channel() == GuestChannel::Egress {
            self.egress_replies
                .lock()
                .expect("egress replies")
                .push((frame.sequence(), frame.payload().to_vec()));
        }
        if frame.channel() == GuestChannel::Stdio(StdioChannel::Stdin) {
            self.log.lock().expect("log").push("stdin");
        }
        if frame.channel()
            == agents::microvm::protocol::GuestChannel::Stdio(
                agents::microvm::protocol::StdioChannel::Stdin,
            )
            && self.failure == Some(Failure::SlowStdin)
        {
            self.log.lock().expect("log").push("slow_stdin");
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(())
    }

    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame> {
        if frame.payload().starts_with(b"mcp-revoke:")
            && self.failure == Some(Failure::SlowGuestMcp)
        {
            self.exchange_active.store(true, Ordering::Release);
            std::thread::sleep(SLOW_GUEST_MCP_EXCHANGE);
            self.exchange_active.store(false, Ordering::Release);
        }
        if let Some(server_id) = frame.payload().strip_prefix(b"mcp-revoke:") {
            self.profile_frames.lock().expect("profile frames").push(frame.payload().to_vec());
            let mut reply = b"mcp-revoked:".to_vec();
            reply.extend_from_slice(server_id);
            return guest_mcp_reply(&frame, reply);
        }
        if let Some(payload) = frame.payload().strip_prefix(b"mcp-install:") {
            self.profile_frames.lock().expect("profile frames").push(frame.payload().to_vec());
            let command: serde_json::Value = serde_json::from_slice(payload).expect("install JSON");
            let mut reply = b"mcp-installed:".to_vec();
            reply.extend_from_slice(command["serverId"].as_str().expect("server id").as_bytes());
            reply.push(b':');
            reply.extend_from_slice(
                command["definitionDigest"].as_str().expect("definition digest").as_bytes(),
            );
            return guest_mcp_reply(&frame, reply);
        }
        if let Some(payload) = frame.payload().strip_prefix(b"mcp-file:") {
            self.profile_frames.lock().expect("profile frames").push(frame.payload().to_vec());
            let command: serde_json::Value = serde_json::from_slice(payload).expect("file JSON");
            let mut reply = b"mcp-file-received:".to_vec();
            reply.extend_from_slice(command["serverId"].as_str().expect("server id").as_bytes());
            reply.push(b':');
            reply.extend_from_slice(
                command["index"].as_u64().expect("chunk index").to_string().as_bytes(),
            );
            return guest_mcp_reply(&frame, reply);
        }
        self.log.lock().expect("log").push("profile_exchange");
        self.profile_frames.lock().expect("profile frames").push(frame.payload().to_vec());
        let prefix = if frame.payload().starts_with(b"oauth-install:") {
            &b"oauth-installed:"[..]
        } else if frame.payload().starts_with(b"oauth-revoke:") {
            &b"oauth-revoked:"[..]
        } else {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            });
        };
        let cli = if frame.payload().starts_with(b"oauth-install:") {
            let length =
                *frame.payload().get(b"oauth-install:".len()).expect("cli length") as usize;
            &frame.payload()[b"oauth-install:".len() + 1..b"oauth-install:".len() + 1 + length]
        } else {
            &frame.payload()[b"oauth-revoke:".len()..]
        };
        let mut payload = prefix.to_vec();
        payload.extend_from_slice(cli);
        if matches!(
            self.failure,
            Some(Failure::BadProfileAck | Failure::BadInstallAckNoRevokeReply)
        ) && frame.payload().starts_with(b"oauth-install:")
        {
            payload.push(b'!');
        }
        if matches!(
            self.failure,
            Some(Failure::NoRevokeReply | Failure::BadInstallAckNoRevokeReply)
        ) && frame.payload().starts_with(b"oauth-revoke:")
        {
            std::thread::sleep(NO_REPLY_DELAY);
        }
        if self.failure == Some(Failure::NoInstallReply)
            && frame.payload().starts_with(b"oauth-install:")
        {
            std::thread::sleep(NO_REPLY_DELAY);
        }
        let reply_sequence = if self.failure == Some(Failure::StaleProfileAck)
            && frame.payload().starts_with(b"oauth-revoke:")
        {
            frame.sequence()
        } else {
            frame.sequence() + 1
        };
        GuestFrame::new(
            frame.channel(),
            frame.session_id().clone(),
            *frame.nonce(),
            reply_sequence,
            payload,
            agents::microvm::protocol::FrameLimits::default(),
        )
    }

    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame> {
        if frame.payload().starts_with(b"mcp-revoke:")
            && self.failure == Some(Failure::SlowGuestMcp)
        {
            self.exchange_active.store(true, Ordering::Release);
            std::thread::sleep(timeout);
            self.exchange_active.store(false, Ordering::Release);
            return Err(Error::AgentTooling { reason: AgentToolingRejection::TimedOut });
        }
        self.exchange(frame)
    }

    fn abort_exchange(&self) -> Result<()> {
        Ok(())
    }

    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        Box::pin(async move {
            loop {
                let available = self.frames_available.notified();
                if !self.ready_empty_frames.load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
                let frame = self.frames.lock().expect("frames").pop_front();
                match frame {
                    Some(frame) => return Ok(frame),
                    None if self.ready_empty_frames.load(Ordering::Acquire)
                        && self.ready_sequence.load(Ordering::Acquire)
                            < EMPTY_FRAME_FLOOD_FRAMES =>
                    {
                        let nonce = self.guest_nonce.lock().expect("guest nonce").expect("nonce");
                        let session_id = self
                            .guest_session_id
                            .lock()
                            .expect("guest session")
                            .clone()
                            .expect("handshake session");
                        return GuestFrame::new(
                            GuestChannel::Stdio(StdioChannel::Stdout),
                            session_id,
                            nonce,
                            self.ready_sequence.fetch_add(1, Ordering::AcqRel),
                            Vec::new(),
                            agents::microvm::protocol::FrameLimits::default(),
                        );
                    }
                    None => {
                        self.frames_drained.notify_one();
                        available.await;
                    }
                }
            }
        })
    }

    fn close_stdin(&self, _sequence: u64) -> Result<()> {
        self.log.lock().expect("log").push("close_stdin");
        let launched = self.doorbell_requests.lock().expect("requests").len();
        self.stdin_closes.lock().expect("stdin closes").push(launched);
        if self.stream_failed.load(Ordering::Acquire) {
            return Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: session_id(),
                cause: None,
            });
        }
        Ok(())
    }

    fn close(&self, _id: &MicroVmSessionId) -> Result<()> {
        self.log.lock().expect("log").push("transport_close");
        if self.failure == Some(Failure::TransportClose) {
            return Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stop,
                session_id: session_id(),
                cause: None,
            });
        }
        Ok(())
    }

    fn open_mcp(&self, _backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>> {
        self.mcp_hellos.lock().expect("mcp hellos").push(hello.to_vec());
        if self.failure == Some(Failure::BlockingMcp) {
            return Ok(Box::new(BlockingMcpStream {
                signal: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
                log: Arc::clone(&self.log),
            }));
        }
        if self.failure == Some(Failure::SlowMcp) {
            self.log.lock().expect("log").push("slow_mcp");
            std::thread::sleep(Duration::from_millis(150));
            return Ok(Box::new(SlowMcpStream { log: Arc::clone(&self.log) }));
        }
        Ok(Box::new(Cursor::new(Vec::new())))
    }

    fn start_egress(
        &self,
        _backend: &BackendHandle,
        _session: &MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _capability: &[u8],
    ) -> Result<()> {
        Ok(())
    }
}

struct SlowMcpStream {
    log: Log,
}

struct BlockingMcpStream {
    signal: Arc<(Mutex<bool>, std::sync::Condvar)>,
    log: Log,
}

impl VmStream for BlockingMcpStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(Self { signal: Arc::clone(&self.signal), log: Arc::clone(&self.log) }))
    }
}

impl Read for BlockingMcpStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.log.lock().expect("log").push("mcp_read_pending");
        let (lock, condition) = &*self.signal;
        let ready = lock.lock().expect("signal");
        let (ready, _) = condition
            .wait_timeout_while(ready, BLOCKING_MCP_READ_TIMEOUT, |ready| !*ready)
            .expect("signal wait");
        if !*ready {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "guest read"));
        }
        bytes[..BLOCKING_MCP_READ_BYTES].copy_from_slice(BLOCKING_MCP_RESPONSE);
        Ok(BLOCKING_MCP_READ_BYTES)
    }
}

impl Write for BlockingMcpStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let (lock, condition) = &*self.signal;
        *lock.lock().expect("signal") = true;
        condition.notify_one();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl VmStream for SlowMcpStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(Self { log: Arc::clone(&self.log) }))
    }
}

impl Read for SlowMcpStream {
    fn read(&mut self, _bytes: &mut [u8]) -> std::io::Result<usize> {
        self.log.lock().expect("log").push("mcp_read");
        std::thread::sleep(Duration::from_millis(150));
        Ok(0)
    }
}

impl Write for SlowMcpStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.log.lock().expect("log").push("mcp_write");
        std::thread::sleep(Duration::from_millis(150));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct FakeClock;
impl SessionClock for FakeClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct Fixture {
    _root: TempDir,
    spec: SessionSpec,
    log: Log,
    change_before_restore: Arc<Mutex<Option<RestoreCacheChange>>>,
    change_after_restore: LateRestoreChange,
    records: Arc<Mutex<Vec<MicroVmRecord>>>,
    unsettled_result: Arc<Mutex<Option<UnsettledResult>>>,
    record_result: Arc<Mutex<Option<UnsettledResult>>>,
    profile_frames: Arc<Mutex<Vec<Vec<u8>>>>,
    mcp_hellos: Arc<Mutex<Vec<Vec<u8>>>>,
    egress_replies: EgressReplies,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    doorbell_reply: Arc<Mutex<Vec<u8>>>,
    measured_io_complete: Arc<Notify>,
    blocked_guest_read: Arc<AtomicBool>,
    fail_cancel_write: Arc<AtomicBool>,
    stream_failed: Arc<AtomicBool>,
    egress_write_blocked: Arc<AtomicBool>,
    frames_drained: Arc<Notify>,
    frames: Arc<Mutex<VecDeque<GuestFrame>>>,
    frames_available: Arc<Notify>,
    ready_empty_frames: Arc<AtomicBool>,
    ready_sequence: Arc<AtomicU64>,
    guest_nonce: Arc<Mutex<Option<[u8; HOST_NONCE_BYTES]>>>,
    launch_gate: Arc<(Mutex<bool>, Condvar)>,
    resume_record: Arc<Notify>,
    stop_fails: Arc<AtomicBool>,
    console_fails: Arc<AtomicBool>,
    in_process_vm_active: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
    probe_lost: Arc<AtomicBool>,
    defer_exit_monitor: Arc<AtomicBool>,
    exit_notify: Arc<Notify>,
    exchange_active: Arc<AtomicBool>,
    stdin_closes: Arc<Mutex<Vec<usize>>>,
    services: SessionServices,
    backend_service: Arc<dyn SessionBackend>,
    record_service: Arc<dyn SessionRecords>,
    gateway_service: Arc<dyn SessionGateway>,
    transport_service: Arc<dyn GuestTransport>,
    clock_service: Arc<dyn SessionClock>,
    worktree: AgentWorktreeIdentity,
    artifacts: SessionArtifacts,
    base_path: PathBuf,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
}

struct FixtureSetup {
    failure: Option<Failure>,
    stream_frames: usize,
    output_bytes: u64,
    empty_frame_channels: Vec<GuestChannel>,
    egress_payloads: Vec<Vec<u8>>,
    trailing_frames: Vec<(GuestChannel, Vec<u8>)>,
    runtime: Duration,
}

impl Fixture {
    fn new(failure: Option<Failure>) -> Self {
        Self::new_with_output_limit(failure, 0, OUTPUT_BYTES)
    }

    fn new_on_live_scratch() -> Self {
        let parent = PathBuf::from(
            std::env::var("GITVANE_MICROVM_SCRATCH_ROOT").expect("external live scratch root"),
        );
        assert!(parent.is_absolute());
        Self::build(
            FixtureSetup {
                failure: None,
                stream_frames: 0,
                output_bytes: OUTPUT_BYTES,
                empty_frame_channels: Vec::new(),
                egress_payloads: Vec::new(),
                trailing_frames: Vec::new(),
                runtime: RUNTIME,
            },
            Some(&parent),
        )
    }

    fn new_with_stream(failure: Option<Failure>, stream_frames: usize) -> Self {
        Self::new_with_output_limit(failure, stream_frames, OUTPUT_BYTES)
    }

    fn new_with_output_limit(
        failure: Option<Failure>,
        stream_frames: usize,
        output_bytes: u64,
    ) -> Self {
        Self::new_with_output_frames(failure, stream_frames, output_bytes, Vec::new())
    }

    fn new_with_output_frames(
        failure: Option<Failure>,
        stream_frames: usize,
        output_bytes: u64,
        empty_frame_channels: Vec<GuestChannel>,
    ) -> Self {
        Self::new_with_egress_payloads(
            failure,
            stream_frames,
            output_bytes,
            empty_frame_channels,
            Vec::new(),
        )
    }

    fn new_with_egress_payloads(
        failure: Option<Failure>,
        stream_frames: usize,
        output_bytes: u64,
        empty_frame_channels: Vec<GuestChannel>,
        egress_payloads: Vec<Vec<u8>>,
    ) -> Self {
        Self::new_with_egress_payloads_and_frames(
            failure,
            stream_frames,
            output_bytes,
            empty_frame_channels,
            egress_payloads,
            Vec::new(),
        )
    }

    fn new_with_egress_payloads_and_frames(
        failure: Option<Failure>,
        stream_frames: usize,
        output_bytes: u64,
        empty_frame_channels: Vec<GuestChannel>,
        egress_payloads: Vec<Vec<u8>>,
        trailing_frames: Vec<(GuestChannel, Vec<u8>)>,
    ) -> Self {
        Self::new_with_egress_payloads_and_frames_and_runtime(
            failure,
            stream_frames,
            output_bytes,
            empty_frame_channels,
            egress_payloads,
            trailing_frames,
            RUNTIME,
        )
    }

    fn new_with_egress_payloads_and_frames_and_runtime(
        failure: Option<Failure>,
        stream_frames: usize,
        output_bytes: u64,
        empty_frame_channels: Vec<GuestChannel>,
        egress_payloads: Vec<Vec<u8>>,
        trailing_frames: Vec<(GuestChannel, Vec<u8>)>,
        runtime: Duration,
    ) -> Self {
        Self::build(
            FixtureSetup {
                failure,
                stream_frames,
                output_bytes,
                empty_frame_channels,
                egress_payloads,
                trailing_frames,
                runtime,
            },
            None,
        )
    }

    fn build(setup: FixtureSetup, parent: Option<&Path>) -> Self {
        let FixtureSetup {
            failure,
            stream_frames,
            output_bytes,
            empty_frame_channels,
            egress_payloads,
            trailing_frames,
            runtime,
        } = setup;
        let root = match parent {
            Some(parent) => tempfile::tempdir_in(parent).expect("external temporary root"),
            None => tempfile::tempdir().expect("temporary root"),
        };
        if let Some(parent) = parent {
            assert_eq!(
                fs::metadata(root.path()).expect("temporary root metadata").dev(),
                fs::metadata(parent).expect("external root metadata").dev(),
            );
        }
        let path = root.path().canonicalize().expect("canonical temp root");
        let checkout = path.join("checkout");
        let repo = Repository::init(&checkout).expect("repository");
        fs::write(checkout.join("README.md"), b"initial").expect("file");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new("README.md")).expect("stage");
        index.write().expect("index write");
        let tree_id = index.write_tree().expect("tree id");
        let tree = repo.find_tree(tree_id).expect("tree");
        let author = Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("author");
        repo.commit(Some("HEAD"), &author, &author, INITIAL_COMMIT, &tree, &[]).expect("commit");
        let worktree = git_engine::create_agent_worktree(
            checkout.to_str().expect("checkout"),
            AgentRunId::from_bytes(RUN_BYTES),
            WorktreeId::from_bytes(WORKTREE_BYTES),
        )
        .expect("agent worktree");
        let scratch_path = path.join("scratch");
        fs::create_dir(&scratch_path).expect("scratch root");
        fs::set_permissions(&scratch_path, fs::Permissions::from_mode(0o700))
            .expect("private scratch root");
        let scratch_root = ScratchRoot::new(scratch_path).expect("scratch root");
        let base = path.join("base.img");
        fs::write(&base, BASE_BYTES).expect("base image");
        fs::set_permissions(&base, fs::Permissions::from_mode(0o444)).expect("read-only base");
        let artifacts = SessionArtifacts::new(
            SessionArtifactFiles {
                manifest: path.join("manifest"),
                manifest_bytes: WORKER_MANIFEST_BYTES.len() as u64,
                kernel: path.join("kernel"),
                kernel_sha256: [1; DIGEST_BYTES],
                kernel_bytes: WORKER_KERNEL_BYTES.len() as u64,
                base_disk: base.clone(),
                base_disk_sha256: sha2::Sha256::digest(BASE_BYTES).into(),
                base_disk_bytes: BASE_BYTES.len() as u64,
            },
            None,
            path.join("runtime"),
        )
        .expect("artifacts");
        let limits = ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, output_bytes, runtime)
            .expect("limits");
        let description = SessionDescription::new(
            AgentRunId::from_bytes(RUN_BYTES),
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            MANIFEST_DIGEST.to_owned(),
        )
        .expect("description");
        let spec = SessionSpec::new(
            description,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            worktree.clone(),
            checkout.clone(),
            artifacts.clone(),
            SessionCapacity::new(scratch_root.clone(), limits),
            REVISION,
        )
        .expect("spec");
        let log = Arc::new(Mutex::new(Vec::new()));
        let change_before_restore = Arc::new(Mutex::new(None));
        let change_after_restore = Arc::new(Mutex::new(None));
        let records = Arc::new(Mutex::new(Vec::new()));
        let unsettled_result = Arc::new(Mutex::new(None));
        let record_result = Arc::new(Mutex::new(None));
        let profile_frames = Arc::new(Mutex::new(Vec::new()));
        let mcp_hellos = Arc::new(Mutex::new(Vec::new()));
        let egress_replies = Arc::new(Mutex::new(Vec::new()));
        let doorbell_requests = Arc::new(Mutex::new(Vec::new()));
        let doorbell_reply = Arc::new(Mutex::new(DOORBELL_REPLY.to_vec()));
        let measured_io_complete = Arc::new(Notify::new());
        let blocked_guest_read = Arc::new(AtomicBool::new(false));
        let fail_cancel_write = Arc::new(AtomicBool::new(false));
        let stream_failed = Arc::new(AtomicBool::new(false));
        let egress_write_blocked = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(Mutex::new(VecDeque::new()));
        let frames_drained = Arc::new(Notify::new());
        let frames_available = Arc::new(Notify::new());
        let ready_empty_frames = Arc::new(AtomicBool::new(false));
        let ready_sequence = Arc::new(AtomicU64::new(FIRST_EVENT_SEQUENCE));
        let guest_nonce = Arc::new(Mutex::new(None));
        let launch_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let resume_record = Arc::new(Notify::new());
        let stop_fails = Arc::new(AtomicBool::new(false));
        let console_fails = Arc::new(AtomicBool::new(false));
        let in_process_vm_active = Arc::new(AtomicBool::new(false));
        let early_exit = Arc::new(AtomicBool::new(false));
        let probe_lost = Arc::new(AtomicBool::new(false));
        let defer_exit_monitor = Arc::new(AtomicBool::new(false));
        let exit_notify = Arc::new(Notify::new());
        let exchange_active = Arc::new(AtomicBool::new(false));
        let mounted_root = Arc::new(Mutex::new(None));
        let mounted_path = Arc::new(Mutex::new(None));
        let stdin_closes = Arc::new(Mutex::new(Vec::new()));
        let backend_service: Arc<dyn SessionBackend> = Arc::new(FakeBackend {
            log: Arc::clone(&log),
            failure,
            change_before_restore: Arc::clone(&change_before_restore),
            change_after_restore: Arc::clone(&change_after_restore),
            stop_fails: Arc::clone(&stop_fails),
            console_fails: Arc::clone(&console_fails),
            in_process_vm_active: Arc::clone(&in_process_vm_active),
            early_exit: Arc::clone(&early_exit),
            probe_lost: Arc::clone(&probe_lost),
            defer_exit_monitor: Arc::clone(&defer_exit_monitor),
            exit_notify: Arc::clone(&exit_notify),
            launch_gate: Arc::clone(&launch_gate),
            worktree_path: worktree.canonical_path.clone(),
            checkout_path: checkout,
            mounted_root: Arc::clone(&mounted_root),
            mounted_path: Arc::clone(&mounted_path),
            doorbell_requests: Arc::clone(&doorbell_requests),
            doorbell_reply: Arc::clone(&doorbell_reply),
            measured_io_complete: Arc::clone(&measured_io_complete),
            blocked_guest_read: Arc::clone(&blocked_guest_read),
            fail_cancel_write: Arc::clone(&fail_cancel_write),
        });
        let record_service: Arc<dyn SessionRecords> = Arc::new(FakeRecords {
            log: Arc::clone(&log),
            failure,
            records: Arc::clone(&records),
            unsettled_result: Arc::clone(&unsettled_result),
            record_result: Arc::clone(&record_result),
            worktree_path: worktree.canonical_path.clone(),
            resume_record: Arc::clone(&resume_record),
        });
        let gateway_service: Arc<dyn SessionGateway> = Arc::new(FakeGateway {
            log: Arc::clone(&log),
            request_failure: false,
            expected_account: None,
        });
        let transport_service: Arc<dyn GuestTransport> = Arc::new(FakeTransport {
            log: Arc::clone(&log),
            stream_failed: Arc::clone(&stream_failed),
            egress_write_blocked: Arc::clone(&egress_write_blocked),
            failure,
            stream_frames,
            empty_frame_channels,
            egress_payloads,
            trailing_frames,
            egress_replies: Arc::clone(&egress_replies),
            frames: Arc::clone(&frames),
            frames_drained: Arc::clone(&frames_drained),
            frames_available: Arc::clone(&frames_available),
            ready_empty_frames: Arc::clone(&ready_empty_frames),
            ready_sequence: Arc::clone(&ready_sequence),
            guest_nonce: Arc::clone(&guest_nonce),
            guest_session_id: Mutex::new(None),
            profile_frames: Arc::clone(&profile_frames),
            mcp_hellos: Arc::clone(&mcp_hellos),
            mounted_root,
            mounted_path,
            exchange_active: Arc::clone(&exchange_active),
            doorbell_requests: Arc::clone(&doorbell_requests),
            stdin_closes: Arc::clone(&stdin_closes),
        });
        let clock_service: Arc<dyn SessionClock> = Arc::new(FakeClock);
        let services = SessionServices::new(
            Arc::clone(&backend_service),
            Arc::clone(&record_service),
            Arc::clone(&gateway_service),
            Arc::clone(&transport_service),
            Arc::clone(&clock_service),
        );
        Self {
            _root: root,
            spec,
            log,
            change_before_restore,
            change_after_restore,
            records,
            unsettled_result,
            record_result,
            profile_frames,
            mcp_hellos,
            egress_replies,
            doorbell_requests,
            doorbell_reply,
            measured_io_complete,
            blocked_guest_read,
            fail_cancel_write,
            stream_failed,
            egress_write_blocked,
            frames_drained,
            frames,
            frames_available,
            ready_empty_frames,
            ready_sequence,
            guest_nonce,
            launch_gate,
            resume_record,
            stop_fails,
            console_fails,
            in_process_vm_active,
            early_exit,
            probe_lost,
            defer_exit_monitor,
            exit_notify,
            exchange_active,
            stdin_closes,
            services,
            backend_service,
            record_service,
            gateway_service,
            transport_service,
            clock_service,
            worktree,
            artifacts,
            base_path: base,
            scratch_root,
            limits,
        }
    }
}

fn assert_stdin_closed_after_cli_launch(log: &Log, stdin_closes: &Mutex<Vec<usize>>, sent: usize) {
    assert!(sent >= 1);
    assert_eq!(*stdin_closes.lock().expect("stdin closes"), vec![sent]);
    let log = log.lock().expect("log");
    let closed = log.iter().position(|entry| *entry == "close_stdin").expect("stdin closed");
    let before_close = &log[..closed];
    assert!(!before_close.is_empty());
    assert!(!before_close.contains(&"revoke"));
}

fn session_id() -> MicroVmSessionId {
    MicroVmSessionId::try_from("a".repeat(SESSION_ID_HEX_BYTES)).expect("session")
}

fn assert_send_static<T: Send + 'static>() {}

#[test]
fn session_handle_is_send_and_static() {
    assert_send_static::<MicroVmSession>();
}

#[test]
fn resource_limits_refuse_zero_and_out_of_envelope_values() {
    let ordinary_limit = agents::microvm::backend::MAX_SCRATCH_BYTES;
    assert!(
        ResourceLimits::new(VCPUS, MEMORY_BYTES, ordinary_limit, OUTPUT_BYTES, RUNTIME).is_ok()
    );
    assert!(matches!(
        ResourceLimits::new(VCPUS, MEMORY_BYTES, ordinary_limit + 1, OUTPUT_BYTES, RUNTIME),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::DiskLimit, .. })
    ));
    let base_ack = cli_ack_timeout(None, RUNTIME).expect("ordinary deadline");
    let reference = ConflictBundleFile {
        path: String::new(),
        sha256: String::new(),
        bytes: agents::conflict_delivery::BUNDLE_SNAPSHOT_BYTES_PER_SECOND as usize + 1,
    };
    let runtime = Duration::from_secs(24 * 60 * 60);
    let snapshot_ack = cli_ack_timeout(Some(&reference), runtime).expect("snapshot deadline");
    assert_eq!(
        snapshot_ack,
        cli_ack_timeout(None, runtime).expect("ordinary") + Duration::from_secs(2)
    );
    assert_eq!(cli_ack_timeout(Some(&reference), base_ack).expect("runtime cap"), base_ack);
    let maximum = ConflictBundleFile {
        bytes: shared_types::conflict_agent::MAX_CONFLICT_AGENT_CONTENT_BYTES,
        ..reference
    };
    assert!(cli_ack_timeout(Some(&maximum), runtime).expect("maximum deadline") > snapshot_ack);
    let rejected = [
        ResourceLimits::new(0, MEMORY_BYTES, SCRATCH_BYTES, OUTPUT_BYTES, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES - 1, SCRATCH_BYTES, OUTPUT_BYTES, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES, 0, OUTPUT_BYTES, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, 0, RUNTIME),
        ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, OUTPUT_BYTES, Duration::ZERO),
    ];
    assert_eq!(rejected.len(), 5);
    for result in rejected {
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::DiskLimit,
            })
        ));
    }
}

#[tokio::test]
async fn preflight_order_and_refusal_population() {
    let failures = [
        (Failure::Artifact, MicroVmStage::Artifact, 1),
        (Failure::Host, MicroVmStage::Preflight, 2),
        (Failure::Sandbox, MicroVmStage::Preflight, 3),
        (Failure::Preparing, MicroVmStage::Preflight, 4),
        (Failure::Launch, MicroVmStage::Boot, 6),
    ];
    assert_eq!(failures.len(), 5);
    for (failure, stage, calls) in failures {
        let fixture = Fixture::new(Some(failure));
        let worktree = fixture.worktree.canonical_path.clone();
        let result = MicroVmSession::start(fixture.spec, fixture.services).await;
        assert!(
            matches!(&result, Err(Error::MicroVmRefused { stage: actual, .. }) if *actual == stage)
                || matches!(&result, Err(Error::MicroVmFailed { stage: actual, .. }) if *actual == stage)
        );
        assert!(fixture.log.lock().expect("log").len() >= calls);
        assert!(!worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).exists());
        assert!(!worktree.join(".gitvane-mount-nonce").exists());
    }
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let log = fixture.log.lock().expect("log").clone();
    assert_eq!(
        &log[..8],
        &["artifact", "host", "sandbox", "preparing", "booting", "launch", "handshake", "issue"]
    );
    assert_eq!(log[8], "ready");
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn scratch_creation_failure_removes_the_guest_git_stage() {
    let fixture = Fixture::new(None);
    let worktree = fixture.worktree.canonical_path.clone();
    let scratch = fixture._root.path().join("scratch");
    fs::rename(&scratch, fixture._root.path().join("moved-scratch")).expect("move scratch root");
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(result, Err(Error::MicroVmRefused { stage: MicroVmStage::Preflight, .. })));
    assert!(!worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).exists());
    assert!(!worktree.join(".gitvane-mount-nonce").exists());
}

#[tokio::test]
async fn selected_account_reaches_session_gateway_issue() {
    const ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";

    let fixture = Fixture::new(None);
    let account = shared_types::account_registry::AccountId::try_from(ACCOUNT_ID.to_owned())
        .expect("account id");
    let gateway = Arc::new(FakeGateway {
        log: Arc::clone(&fixture.log),
        request_failure: false,
        expected_account: Some(account.clone()),
    });
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        gateway,
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let (session, _events) =
        MicroVmSession::start(fixture.spec.with_egress_account_id(Some(account)), services)
            .await
            .expect("selected session");
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn handshake_mismatches_stop_before_ready() {
    let cases = [Failure::HandshakeNonce, Failure::HandshakeSession];
    assert_eq!(cases.len(), 2);
    for failure in cases {
        let fixture = Fixture::new(Some(failure));
        let result = MicroVmSession::start(fixture.spec, fixture.services).await;
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })
        ));
        let log = fixture.log.lock().expect("log");
        assert!(log.contains(&"backend_stop"));
        assert!(!log.contains(&"ready"));
    }
}

#[tokio::test]
async fn changed_worktree_refuses_before_artifact_preflight() {
    let fixture = Fixture::new(None);
    let path = fixture.worktree.canonical_path.clone();
    fs::rename(&path, path.with_extension("moved")).expect("move worktree");
    fs::create_dir(&path).expect("replacement worktree");
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::Preflight
                && cause.operation == HostOperation::Owner
                && cause.predicate == HostPredicate::WorktreeOwner
    ));
    assert!(fixture.log.lock().expect("log").is_empty());
}

#[tokio::test]
async fn changed_worktree_refuses_immediately_before_launch() {
    let fixture = Fixture::new(Some(Failure::WorktreeMovedBeforeLaunch));
    let worktree = fixture.worktree.canonical_path.clone();
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(&result, Err(Error::PrimaryCleanup { .. })));
    assert!(matches!(
        result.as_ref().err().expect("changed worktree").root_cause(),
        Error::MicroVmHostRejected { cause }
            if cause.phase == MicroVmStage::Mount
                && cause.operation == HostOperation::PathIdentity
                && cause.predicate == HostPredicate::SameIdentity
    ));
    assert!(matches!(
        result.as_ref().err().expect("changed worktree").cleanup(),
        Some(Error::MicroVmTeardown { residue, .. })
            if residue.iter().any(|item| item.kind == ResidueKind::Overlay)
    ));
    let log = fixture.log.lock().expect("log");
    assert!(!log.contains(&"launch"));
    drop(log);
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, MicroVmState::Stopping);
    assert!(records[0].residue.iter().any(|item| item.kind == ResidueKind::Overlay));
    assert!(!Path::new(&records[0].scratch_path).exists());
    assert!(
        worktree.with_extension("moved").join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).is_dir()
    );
    assert!(!worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

#[tokio::test]
async fn hardlink_added_during_mount_refuses_before_guest_task() {
    let fixture = Fixture::new(Some(Failure::MountHardlink));
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::Mount
                && cause.operation == HostOperation::Scan
                && cause.predicate == HostPredicate::SingleLink
    ));
    let log = fixture.log.lock().expect("log");
    assert!(log.contains(&"launch"));
    assert!(log.contains(&"backend_stop"));
    assert!(!log.contains(&"handshake"));
}

#[tokio::test]
async fn swapped_attached_share_is_refused_and_challenge_removed() {
    let fixture = Fixture::new(Some(Failure::MountSwapped));
    let worktree = fixture.worktree.canonical_path.clone();
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::ShareMountMismatch,
        })
    ));
    let log = fixture.log.lock().expect("log");
    assert!(log.contains(&"launch"));
    assert!(log.contains(&"handshake"));
    assert!(log.contains(&"backend_stop"));
    assert!(!log.contains(&"issue"));
    assert_no_share_challenge(&worktree);
    assert_no_share_challenge(&worktree.with_extension("attached"));
}

#[tokio::test]
async fn matching_attached_share_is_accepted_and_challenge_removed() {
    let fixture = Fixture::new(Some(Failure::MountMatching));
    let worktree = fixture.worktree.canonical_path.clone();
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("matching mount");
    assert!(fixture.log.lock().expect("log").contains(&"issue"));
    assert_no_share_challenge(&worktree);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn challenge_cleanup_failure_on_mount_refusal_is_typed() {
    let fixture = Fixture::new(Some(Failure::MountCleanupRefusal));
    let worktree = fixture.worktree.canonical_path.clone();
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    let error = result.err().expect("mount cleanup must fail");
    assert!(matches!(
        error.root_cause(),
        Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        }
    ));
    assert!(matches!(
        error.cleanup(),
        Some(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
    assert!(!fixture.log.lock().expect("log").contains(&"issue"));
    assert_mount_cleanup_residue(&fixture.records, MicroVmState::Stopping);
    remove_replaced_challenge(&worktree);
}

#[tokio::test]
async fn challenge_cleanup_failure_on_handshake_timeout_is_typed() {
    let fixture = Fixture::new(Some(Failure::MountCleanupTimeout));
    let worktree = fixture.worktree.canonical_path.clone();
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    let error = result.err().expect("mount cleanup must fail");
    assert!(matches!(
        error.root_cause(),
        Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        }
    ));
    assert!(matches!(
        error.cleanup(),
        Some(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    ));
    assert!(!fixture.log.lock().expect("log").contains(&"issue"));
    assert_mount_cleanup_residue(&fixture.records, MicroVmState::Stopping);
    remove_replaced_challenge(&worktree);
}

#[tokio::test]
async fn challenge_cleanup_failure_on_start_cancellation_records_mount_residue() {
    let fixture = Fixture::new(Some(Failure::MountCleanupCancellation));
    let worktree = fixture.worktree.canonical_path.clone();
    let log = Arc::clone(&fixture.log);
    let records = Arc::clone(&fixture.records);
    let task = tokio::spawn(MicroVmSession::start(fixture.spec, fixture.services));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"challenge_replaced") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("challenge replaced");
    task.abort();
    let _ = task.await;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if records.lock().expect("records").iter().any(|row| {
                row.session.state == MicroVmState::Failed
                    && row.residue.iter().any(|item| item.kind == ResidueKind::Mount)
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("mount cleanup residue");
    assert_mount_cleanup_residue(&records, MicroVmState::Failed);
    assert!(!log.lock().expect("log").contains(&"issue"));
    remove_replaced_challenge(&worktree);
}

fn assert_mount_cleanup_residue(
    records: &Arc<Mutex<Vec<MicroVmRecord>>>,
    expected_state: MicroVmState,
) {
    let records = records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, expected_state);
    assert!(records[0].residue.iter().any(|item| item.kind == ResidueKind::Mount));
}

fn remove_replaced_challenge(path: &Path) {
    let entries: Vec<_> = fs::read_dir(path).expect("share directory").collect();
    assert!(!entries.is_empty());
    let challenge: Vec<_> = entries
        .into_iter()
        .map(|entry| entry.expect("share entry"))
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".gitvane-share-"))
        .collect();
    assert_eq!(challenge.len(), 1);
    assert!(challenge[0].file_type().expect("challenge type").is_dir());
    fs::remove_dir(challenge[0].path()).expect("remove replaced challenge");
}

fn assert_no_share_challenge(path: &Path) {
    let entries: Vec<_> = fs::read_dir(path).expect("share directory").collect();
    assert!(!entries.is_empty());
    assert!(entries.iter().all(|entry| {
        !entry
            .as_ref()
            .expect("share entry")
            .file_name()
            .to_string_lossy()
            .starts_with(".gitvane-share-")
    }));
}

#[tokio::test]
async fn missing_mount_attestation_is_refused_before_guest_task() {
    let fixture = Fixture::new(Some(Failure::MountMissing));
    let worktree = fixture.worktree.canonical_path.clone();
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::ShareMountMismatch,
        })
    ));
    let log = fixture.log.lock().expect("log");
    assert!(log.contains(&"handshake"));
    assert!(log.contains(&"backend_stop"));
    assert!(!log.contains(&"issue"));
    assert_no_share_challenge(&worktree);
}

#[tokio::test]
async fn scratch_refusal_precedes_preparing_record() {
    let fixture = Fixture::new(None);
    fs::set_permissions(&fixture.base_path, fs::Permissions::from_mode(0o644))
        .expect("change base permissions");
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
    assert_eq!(fixture.log.lock().expect("log").as_slice(), &["artifact", "host", "sandbox"]);
    assert!(fixture.records.lock().expect("records").is_empty());
}

#[tokio::test]
async fn oversized_stdin_is_refused_before_copying() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let oversized =
        vec![0_u8; agents::microvm::protocol::FrameLimits::default().max_payload_bytes() + 1];
    let result = session.write_stdin(&oversized).await;
    assert!(matches!(result, Err(Error::MicroVmRefused { stage: MicroVmStage::Stream, .. })));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn stop_is_idempotent_and_emits_one_exit_after_revoke() {
    let fixture = Fixture::new(None);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let first = session.stop(STOP_GRACE).await.expect("first stop");
    let second = session.stop(STOP_GRACE).await.expect("second stop");
    assert_eq!(first, second);
    let event = events.recv().await.expect("terminal event");
    assert!(
        matches!(event, SessionEvent::Exited { sequence, outcome: GuestExit::Code { code: 0 } } if sequence > 0)
    );
    assert!(events.try_recv().is_err());
    let log = fixture.log.lock().expect("log");
    let revoke = log.iter().position(|entry| *entry == "revoke").expect("revoke");
    let backend = log.iter().position(|entry| *entry == "backend_stop").expect("backend stop");
    assert!(revoke < backend);
    assert_eq!(log.iter().filter(|entry| **entry == "backend_stop").count(), 1);
}

#[tokio::test]
async fn idle_ready_session_discards_blank_scratch_without_residue() {
    let fixture = Fixture::new(None);
    let records = Arc::clone(&fixture.records);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let scratch_path = records.lock().expect("records")[0].scratch_path.clone();
    let scratch = fs::read(&scratch_path).expect("blank scratch");
    assert!(!scratch.is_empty());
    assert!(scratch.iter().all(|byte| *byte == 0));
    let report = session.stop(STOP_GRACE).await.expect("idle stop");
    assert_eq!(report.scratch_usage, ScratchUsage::Measured(0));
    assert!(report.overlay_removed);
    assert!(report.residue.is_empty());
    assert!(!Path::new(&scratch_path).exists());
}

#[tokio::test]
async fn failed_guest_stream_closes_transport_without_socket_residue() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    fixture.stream_failed.store(true, Ordering::Release);
    let report = session.stop(STOP_GRACE).await.expect("teardown after stream failure");
    assert!(report.guest_stopped);
    assert!(report.residue.is_empty());
    let log = fixture.log.lock().expect("log");
    assert!(log.contains(&"close_stdin"));
    assert!(log.contains(&"transport_close"));
    assert!(log.contains(&"backend_stop"));
}

#[tokio::test]
async fn failed_stdin_close_is_retried_during_stop() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    fixture.stream_failed.store(true, Ordering::Release);
    assert!(matches!(
        session.close_stdin().await,
        Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })
    ));
    fixture.stream_failed.store(false, Ordering::Release);
    let report = session.stop(STOP_GRACE).await.expect("stop");
    assert!(report.residue.is_empty());
    assert_eq!(fixture.stdin_closes.lock().expect("stdin closes").as_slice(), &[0, 0]);
}

#[tokio::test]
async fn failed_stdin_close_is_accounted_when_stop_fails() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let id = session.description().session_id.clone();
    fixture.stream_failed.store(true, Ordering::Release);
    assert!(matches!(
        session.close_stdin().await,
        Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })
    ));
    fixture.stop_fails.store(true, Ordering::Release);
    let error = session.stop(STOP_GRACE).await.expect_err("failed teardown");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("expected teardown residue");
    };
    assert!(!residue.is_empty());
    assert!(residue.iter().any(|item| {
        item.kind == ResidueKind::Socket && item.identifier == format!("{id}:stdin")
    }));
    assert_eq!(fixture.stdin_closes.lock().expect("stdin closes").as_slice(), &[0, 0]);
}

#[test]
fn native_transport_reports_shutdown_failure() {
    let transport = agents::microvm::session::NativeGuestTransport::new();
    let file = tempfile::tempfile().expect("regular file");
    transport
        .install_abort_descriptor_for_test(&session_id(), file.into())
        .expect("install abort descriptor");
    assert!(matches!(
        transport.close(&session_id()),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Stop, .. })
    ));
}

#[tokio::test]
async fn failed_transport_shutdown_is_recorded_as_socket_residue() {
    let fixture = Fixture::new(Some(Failure::TransportClose));
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let session_id = session.description().session_id.clone();
    let error = session.stop(STOP_GRACE).await.expect_err("socket residue refuses clean stop");
    let Error::MicroVmTeardown { session_id: stopped, residue } = error else {
        panic!("expected teardown residue");
    };
    assert_eq!(stopped, session_id);
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].kind, ResidueKind::Socket);
    assert_eq!(residue[0].identifier, stopped.as_str());
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.session_id, stopped);
    assert_eq!(records[0].residue, residue);
    assert!(fixture.log.lock().expect("log").contains(&"backend_stop"));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn stopped_vm_recovers_without_scratch_while_host_remains_alive() {
    let fixture = Fixture::new(Some(Failure::TransportClose));
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    assert!(matches!(session.stop(STOP_GRACE).await, Err(Error::MicroVmTeardown { .. })));
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.session.state, MicroVmState::Stopping);
    assert!(!Path::new(&record.scratch_path).parent().expect("session directory").exists());
    let identity: serde_json::Value =
        serde_json::from_str(&record.process_identity).expect("identity");
    assert_eq!(identity["backend_exited"], true);
    assert!(
        agents::process_identity_live_json(identity["backend"].as_str().expect("backend"))
            .expect("host remains alive")
    );
    let report = NativeSessionBackend.recover(record, RunAttempt::new(1)).expect("recover");
    assert!(report.guest_stopped);
    assert!(report.overlay_removed);
    assert!(report.residue.is_empty());
    let mut mismatched = record.clone();
    mismatched.run_fence += 1;
    assert!(matches!(
        NativeSessionBackend.recover(&mismatched, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn failed_backend_stop_never_records_exit_proof_or_reclaims_scratch() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    fixture.stop_fails.store(true, Ordering::Release);
    assert!(matches!(session.stop(STOP_GRACE).await, Err(Error::MicroVmTeardown { .. })));
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    let record = &records[0];
    let identity: serde_json::Value =
        serde_json::from_str(&record.process_identity).expect("identity");
    assert_eq!(identity["backend_exited"], false);
    assert!(Path::new(&record.scratch_path).is_file());
    assert!(matches!(
        NativeSessionBackend.recover(record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(Path::new(&record.scratch_path).is_file());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn exit_proof_persistence_failure_retains_scratch_for_recovery() {
    let fixture = Fixture::new(Some(Failure::ExitProof));
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let error = session.stop(STOP_GRACE).await.expect_err("unpersisted exit");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("expected teardown residue");
    };
    assert!(!residue.is_empty());
    assert!(residue.iter().any(|item| item.kind == ResidueKind::Record));
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    let record = &records[0];
    let identity: serde_json::Value =
        serde_json::from_str(&record.process_identity).expect("identity");
    assert_eq!(identity["backend_exited"], false);
    assert!(Path::new(&record.scratch_path).is_file());
    assert!(matches!(
        NativeSessionBackend.recover(record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(Path::new(&record.scratch_path).is_file());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn exited_vm_recovery_refuses_replaced_scratch_directory_symlink() {
    let fixture = Fixture::new(Some(Failure::TransportClose));
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    assert!(matches!(session.stop(STOP_GRACE).await, Err(Error::MicroVmTeardown { .. })));
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    let record = &records[0];
    let identity: serde_json::Value =
        serde_json::from_str(&record.process_identity).expect("identity");
    assert_eq!(identity["backend_exited"], true);
    let session_path = Path::new(&record.scratch_path).parent().expect("session directory");
    assert!(!session_path.exists());
    let outside = fixture._root.path().join("outside-scratch");
    fs::create_dir(&outside).expect("outside directory");
    let sentinel = outside.join("sentinel");
    fs::write(&sentinel, b"retained").expect("sentinel");
    std::os::unix::fs::symlink(&outside, session_path).expect("replacement symlink");
    assert!(matches!(
        NativeSessionBackend.recover(record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(fs::symlink_metadata(session_path).expect("symlink metadata").is_symlink());
    assert_eq!(fs::read(sentinel).expect("retained sentinel"), b"retained");
}

#[tokio::test]
async fn stdout_frames_remain_complete_and_exit_sequence_is_later() {
    let fixture = Fixture::new_with_stream(None, STREAM_FRAME_COUNT);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let mut last_sequence = 0;
    let mut bytes = Vec::new();
    for index in 0..STREAM_FRAME_COUNT {
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("output deadline")
            .expect("output event");
        match event {
            SessionEvent::Stdout { sequence, bytes: frame } => {
                assert!(sequence > last_sequence);
                last_sequence = sequence;
                assert_eq!(frame.as_slice().len(), STREAM_FRAME_BYTES);
                assert!(frame.as_slice().iter().all(|byte| *byte == index as u8));
                bytes.extend_from_slice(frame.as_slice());
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(bytes.len(), STREAM_FRAME_COUNT * STREAM_FRAME_BYTES);
    session.stop(STOP_GRACE).await.expect("stop");
    let terminal = events.recv().await.expect("terminal event");
    assert!(matches!(terminal, SessionEvent::Exited { sequence, .. } if sequence > last_sequence));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn output_quota_emits_truncation_before_exit() {
    let fixture = Fixture::new_with_output_limit(None, 3, STREAM_FRAME_BYTES as u64);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("stdout deadline")
        .expect("stdout event");
    let truncated = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("truncation deadline")
        .expect("truncation event");
    let terminal = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("terminal deadline")
        .expect("terminal event");
    let SessionEvent::Stdout { sequence: first_sequence, .. } = first else {
        panic!("expected stdout");
    };
    let SessionEvent::OutputTruncated { sequence: truncation_sequence, dropped_bytes } = truncated
    else {
        panic!("expected truncation");
    };
    let SessionEvent::Exited {
        sequence: exit_sequence,
        outcome: GuestExit::HostRejected { cause },
    } = terminal
    else {
        panic!("expected host rejection: {terminal:?}");
    };
    assert_eq!(cause.phase, MicroVmStage::Stream);
    assert_eq!(cause.operation, HostOperation::Monitor);
    assert_eq!(cause.predicate, HostPredicate::OperationSucceeded);
    assert_eq!(cause.source, HostFailureSource::Failed(None));
    assert_eq!(dropped_bytes, STREAM_FRAME_BYTES as u64);
    assert!(first_sequence < truncation_sequence && truncation_sequence < exit_sequence);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn teardown_residue_is_durable_and_never_clean() {
    let fixture = Fixture::new(None);
    let base_view = Arc::new(());
    let retained_base_view = Arc::downgrade(&base_view);
    let spec = SessionSpec::new(
        fixture.spec.description().clone(),
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        fixture.worktree.clone(),
        fixture._root.path().join("checkout"),
        fixture.artifacts.clone().with_base_view_lease(base_view),
        SessionCapacity::new(fixture.scratch_root.clone(), fixture.limits),
        REVISION,
    )
    .expect("spec with base view lease");
    fixture.stop_fails.store(true, Ordering::Release);
    let (session, _events) = MicroVmSession::start(spec, fixture.services).await.expect("start");
    let scratch_path = fixture.records.lock().expect("records")[0].scratch_path.clone();
    let result = session.stop(STOP_GRACE).await;
    assert!(
        matches!(result, Err(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty())
    );
    {
        let records = fixture.records.lock().expect("records");
        assert_eq!(records.len(), 1);
        assert!(!records[0].residue.is_empty());
        assert_eq!(records[0].session.state, MicroVmState::Stopping);
    }
    assert!(Path::new(&scratch_path).is_file());
    assert!(matches!(session.stop(STOP_GRACE).await, Err(Error::MicroVmTeardown { .. })));
    assert!(Path::new(&scratch_path).is_file());
    drop(session);
    assert!(retained_base_view.upgrade().is_some());
}

#[tokio::test]
async fn stopped_session_reports_guest_scratch_usage() {
    const FREE_BLOCKS: u32 = 2;
    const EXPECTED_USED_BYTES: u64 = 2048;
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let scratch_path = fixture.records.lock().expect("records")[0].scratch_path.clone();
    write_scratch_usage(Path::new(&scratch_path), EXT4_BLOCK_COUNT);
    let mut disk = fs::OpenOptions::new().write(true).open(scratch_path).expect("scratch disk");
    disk.seek(SeekFrom::Start(EXT4_SUPERBLOCK_OFFSET + EXT4_FREE_COUNT_OFFSET))
        .expect("free blocks");
    disk.write_all(&FREE_BLOCKS.to_le_bytes()).expect("free blocks");
    assert_eq!(session.scratch_used_bytes().expect("live usage"), EXPECTED_USED_BYTES);
    let report = session.stop(STOP_GRACE).await.expect("stop");
    assert_eq!(report.scratch_usage, ScratchUsage::Measured(EXPECTED_USED_BYTES));
}

#[tokio::test]
async fn superblockless_nonzero_scratch_reports_unavailable_usage_after_removal() {
    let fixture = Fixture::new(None);
    let records = Arc::clone(&fixture.records);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let scratch_path = records.lock().expect("records")[0].scratch_path.clone();
    let mut disk = fs::OpenOptions::new().write(true).open(&scratch_path).expect("scratch disk");
    disk.seek(SeekFrom::Start(SCRATCH_BYTES - 1)).expect("scratch end");
    disk.write_all(&[1]).expect("nonzero scratch");
    let report = session.stop(STOP_GRACE).await.expect("stop");
    assert_eq!(report.scratch_usage, ScratchUsage::Unavailable);
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!Path::new(&scratch_path).exists());
    {
        let records = records.lock().expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session.state, MicroVmState::Stopped);
        assert!(records[0].residue.is_empty());
    }
    assert_eq!(session.stop(STOP_GRACE).await.expect("repeat stop"), report);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn failed_worker_launch_reports_unavailable_usage_without_deadlock() {
    let fixture = Fixture::new(None);
    let root = fixture.base_path.parent().expect("canonical fixture root");
    let manifest = root.join("worker-manifest");
    let kernel = root.join("worker-kernel");
    fs::write(&manifest, WORKER_MANIFEST_BYTES).expect("manifest");
    fs::write(&kernel, WORKER_KERNEL_BYTES).expect("kernel");
    let artifacts = SessionArtifacts::new(
        SessionArtifactFiles {
            manifest,
            manifest_bytes: WORKER_MANIFEST_BYTES.len() as u64,
            kernel: kernel.clone(),
            kernel_sha256: sha2::Sha256::digest(WORKER_KERNEL_BYTES).into(),
            kernel_bytes: WORKER_KERNEL_BYTES.len() as u64,
            base_disk: fixture.base_path.clone(),
            base_disk_sha256: sha2::Sha256::digest(BASE_BYTES).into(),
            base_disk_bytes: BASE_BYTES.len() as u64,
        },
        None,
        root.join("worker-runtime"),
    )
    .expect("worker artifacts");
    let backend = Arc::new(
        MicroVmWorkerBackend::new(
            fixture.spec.description().architecture,
            format!("{:x}", sha2::Sha256::digest(WORKER_MANIFEST_BYTES)),
            artifacts,
            fixture.scratch_root.clone(),
            fixture.limits,
        )
        .expect("worker backend"),
    );
    fs::remove_file(kernel).expect("remove kernel after verification");
    let id = fixture.spec.description().session_id.clone();
    let worktree = fixture.worktree.canonical_path.clone();
    let directory = Arc::new(fs::File::open(&worktree).expect("held worktree"));
    let launch = ContainedVmLaunch::new(worktree, root.join("checkout"), directory, FENCE);
    assert!(backend.start(id.clone(), launch).await.is_err());
    let scratch_path = ScratchLayer::planned_path(&fixture.scratch_root, &id);
    assert!(scratch_path.is_file());
    let runtime = tokio::runtime::Handle::current();
    let stopping = Arc::clone(&backend);
    let stop_id = id.clone();
    let result = tokio::time::timeout(
        WORKER_STOP_DEADLINE,
        tokio::task::spawn_blocking(move || runtime.block_on(stopping.stop_start(stop_id))),
    )
    .await
    .expect("stop deadline")
    .expect("stop task");
    let report = result.expect("stop");
    assert_eq!(report.scratch_usage, ScratchUsage::Unavailable);
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!scratch_path.exists());
    assert_eq!(backend.stop_start(id).await.expect("repeat stop"), report);
}

#[tokio::test]
async fn changed_worktree_identity_refuses_mcp() {
    let fixture = Fixture::new(None);
    let path = fixture.worktree.canonical_path.clone();
    let run_id = fixture.spec.description().run_id;
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    fs::rename(&path, path.with_extension("moved")).expect("move worktree");
    fs::create_dir(&path).expect("replacement worktree");
    let result = session
        .open_host_mcp_channel(
            run_id,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            agents::microvm::backend::RELAY_PORT,
        )
        .await;
    assert!(matches!(
        result,
        Err(Error::MicroVmHostRejected { cause })
            if cause.phase == MicroVmStage::ShareRevalidation
                && cause.operation == HostOperation::PathIdentity
                && cause.predicate == HostPredicate::SameIdentity
    ));
    let stopped = session.stop(STOP_GRACE).await.expect_err("displaced worktree residue");
    let Error::MicroVmTeardown { residue, .. } = stopped else {
        panic!("expected teardown residue");
    };
    assert!(residue.iter().any(|item| item.kind == ResidueKind::Overlay));
    assert!(path.with_extension("moved").join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).is_dir());
    assert!(!path.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

#[tokio::test]
async fn child_exit_without_guest_report_is_lost() {
    let fixture = Fixture::new(None);
    fixture.early_exit.store(true, Ordering::Release);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("terminal deadline")
        .expect("terminal event");
    assert!(matches!(
        event,
        SessionEvent::Exited { outcome: GuestExit::Failed { stage: MicroVmStage::Stream }, .. }
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn live_session_keeps_fetched_layer_lease_until_stop() {
    const LAYER_BYTES: &[u8] = b"running codex layer";
    const REPLACEMENT_BYTES: &[u8] = b"replacement codex layer";
    let fixture = Fixture::new(None);
    let cache = GuestLayerCache::new(fixture._root.path()).expect("cache");
    let source = fixture._root.path().join("layer-source");
    fs::write(&source, LAYER_BYTES).expect("layer source");
    let digest = format!("{:x}", sha2::Sha256::digest(LAYER_BYTES));
    let object = cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest.clone(),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("installed layer");
    let lease = cache.lease_object(&digest).expect("fetched layer lease");
    let artifacts = fixture.artifacts.clone().with_layers(vec![
        GuestLayerDisk::new(
            "codex".to_owned(),
            object.clone(),
            sha2::Sha256::digest(LAYER_BYTES).into(),
            LAYER_BYTES.len() as u64,
        )
        .with_lease(Arc::new(lease)),
    ]);
    let spec = SessionSpec::new(
        fixture.spec.description().clone(),
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        fixture.worktree.clone(),
        fixture._root.path().join("checkout"),
        artifacts,
        SessionCapacity::new(fixture.scratch_root.clone(), fixture.limits),
        REVISION,
    )
    .expect("session spec");
    let (session, _events) = MicroVmSession::start(spec, fixture.services).await.expect("start");
    fs::write(&source, REPLACEMENT_BYTES).expect("replacement source");
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: format!("{:x}", sha2::Sha256::digest(REPLACEMENT_BYTES)),
                bytes: REPLACEMENT_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("replacement layer");
    let candidates =
        fs::read_dir(object.parent().expect("object directory")).expect("objects").count();
    assert_eq!(candidates, 2);
    assert_eq!(cache.prune().expect("prune live session"), 0);
    assert!(object.exists());
    session.stop(STOP_GRACE).await.expect("stop");
    assert_eq!(cache.prune().expect("prune stopped session"), 1);
    assert!(!object.exists());
}

#[tokio::test]
async fn runner_recovery_retains_unproven_resources() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let description = fixture.spec.description().clone();
    let initial_residue = TeardownResidue {
        kind: ResidueKind::Socket,
        identifier: format!("{}:original-close", description.session_id),
    };
    fixture.records.lock().expect("records").push(MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: "unproven".to_owned(),
        scratch_path: "unproven".to_owned(),
        worktree_identity: "unproven".to_owned(),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: vec![initial_residue.clone()],
    });
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    assert_eq!(runner.isolation(), IsolationClass::MicroVm);
    let result = runner
        .recover_lost(run_id, RunAttempt::new(1), RepositoryLeaseFence::new(FENCE).expect("fence"))
        .await;
    assert!(
        matches!(result, Err(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty())
    );
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, MicroVmState::Preparing);
    assert_eq!(records[0].residue.len(), 2);
    assert!(records[0].residue.contains(&initial_residue));
}

#[tokio::test]
async fn runner_recovery_proves_absent_session_never_started() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    let fence = RepositoryLeaseFence::new(FENCE).expect("fence");
    let proof = runner
        .recover_lost(run_id, RunAttempt::new(RECOVERY_ATTEMPT), fence)
        .await
        .expect("recovery")
        .expect("stop proof");
    let next_fence = RepositoryLeaseFence::new(FENCE + 1).expect("advanced fence");
    assert!(proof.confirms_fenced_attempt(
        run_id,
        RunAttempt::new(RECOVERY_ATTEMPT),
        fence,
        next_fence,
    ));
    assert_eq!(fixture.records.lock().expect("records").len(), 0);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn legacy_reused_pid_and_missing_overlay_settle_stopping_session() {
    let fixture = Fixture::new(None);
    let description = fixture.spec.description();
    let id = description.session_id.clone();
    let run_id = description.run_id;
    let scratch_path = ScratchLayer::planned_path(&fixture.scratch_root, &id);
    let mut child = Command::new("/bin/sleep").arg("30").spawn().expect("other process");
    let residue = [ResidueKind::Record, ResidueKind::VmProcess, ResidueKind::Overlay]
        .into_iter()
        .map(|kind| TeardownResidue { kind, identifier: id.as_str().to_owned() })
        .collect::<Vec<_>>();
    assert_eq!(residue.len(), 3);
    let mut session = description.clone();
    session.state = MicroVmState::Stopping;
    fixture.records.lock().expect("records").push(MicroVmRecord {
        session,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: serde_json::json!({
            "session_id": id.as_str(),
            "run_fence": FENCE,
            "backend": format!("pid:{}", child.id()),
        })
        .to_string(),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue,
    });
    let records = Arc::clone(&fixture.records);
    let services = SessionServices::new(
        Arc::new(NativeSessionBackend),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        services,
    )
    .expect("runner");
    let fence = RepositoryLeaseFence::new(FENCE).expect("fence");
    let recovery = runner.recover_lost(run_id, RunAttempt::new(1), fence).await;
    child.kill().expect("stop other process");
    child.wait().expect("reap other process");
    let proof = recovery.expect("recovery").expect("proof");
    runner.complete_recovery(proof).await.expect("complete recovery");
    let rows = records.lock().expect("records");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.state, MicroVmState::Stopped);
    assert!(rows[0].residue.is_empty());
}

#[cfg(target_os = "macos")]
fn stopping_recovery_record(fixture: &Fixture) -> MicroVmRecord {
    let description = fixture.spec.description();
    let id = description.session_id.clone();
    let mut session = description.clone();
    session.state = MicroVmState::Stopping;
    MicroVmRecord {
        session,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: exited_process_identity(&id, fixture._root.path()),
        scratch_path: ScratchLayer::planned_path(&fixture.scratch_root, &id)
            .to_str()
            .expect("scratch path")
            .to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    }
}

#[cfg(target_os = "macos")]
const GUEST_SETUP_STAGE_TEST_SUFFIX: &str = "69-1";

#[cfg(target_os = "macos")]
#[test]
fn exited_host_removes_abandoned_guest_setup_merge() {
    let fixture = Fixture::new(None);
    let guest = fixture.worktree.canonical_path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    git_engine::stage_microvm_worktree_gitdir(&fixture.worktree.canonical_path)
        .expect("guest directory");
    let stage = fixture.worktree.canonical_path.join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_TEST_SUFFIX
    ));
    let next = stage.join(git_engine::GUEST_SETUP_MERGE_NEXT);
    fs::create_dir_all(next.join(MICROVM_WORKTREE_GIT_DIRECTORY)).expect("next guest directory");
    fs::create_dir(stage.join(git_engine::GUEST_SETUP_MERGE_OLD)).expect("old directory");
    assert_eq!(
        fs::read_dir(stage.join(git_engine::GUEST_SETUP_MERGE_OLD))
            .expect("empty old directory")
            .count(),
        0
    );
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"").expect("building marker");
    fs::hard_link(guest.join("config"), next.join(MICROVM_WORKTREE_GIT_DIRECTORY).join("config"))
        .expect("hardlinked guest config");
    assert_eq!(fs::metadata(guest.join("config")).expect("config metadata").nlink(), 2);
    let record = stopping_recovery_record(&fixture);
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("clean recovery");
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!stage.exists());
    assert!(!guest.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn ready_guest_setup_merge_retains_every_old_file_and_names_stage() {
    let fixture = Fixture::new(None);
    let stage = fixture.worktree.canonical_path.join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_TEST_SUFFIX
    ));
    let old = stage.join(git_engine::GUEST_SETUP_MERGE_OLD);
    fs::create_dir_all(old.join("nested")).expect("old directory");
    let original = old.join("original");
    let nested = old.join("nested").join("saved");
    fs::write(&original, b"original content").expect("original file");
    fs::write(&nested, b"nested content").expect("nested file");
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"").expect("building marker");
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_READY), b"").expect("ready marker");
    let error = NativeSessionBackend
        .recover(&stopping_recovery_record(&fixture), RunAttempt::new(1))
        .expect_err("committed stage must be retained");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("expected teardown residue");
    };
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].kind, ResidueKind::Overlay);
    assert_eq!(residue[0].identifier, stage.display().to_string());
    assert_eq!(fs::read(&original).expect("original retained"), b"original content");
    assert_eq!(fs::read(&nested).expect("nested retained"), b"nested content");
    assert!(stage.join(git_engine::GUEST_SETUP_MERGE_READY).is_file());
}

#[cfg(target_os = "macos")]
#[test]
fn nonempty_old_without_ready_is_retained_and_names_stage() {
    let fixture = Fixture::new(None);
    let stage = fixture.worktree.canonical_path.join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_TEST_SUFFIX
    ));
    let old = stage.join(git_engine::GUEST_SETUP_MERGE_OLD);
    fs::create_dir_all(&old).expect("old directory");
    let original = old.join("original");
    fs::write(&original, b"original content").expect("original file");
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"").expect("building marker");
    let error = NativeSessionBackend
        .recover(&stopping_recovery_record(&fixture), RunAttempt::new(1))
        .expect_err("nonempty old must be retained");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("expected teardown residue");
    };
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].kind, ResidueKind::Overlay);
    assert_eq!(residue[0].identifier, stage.display().to_string());
    assert_eq!(fs::read(&original).expect("original retained"), b"original content");
    assert!(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING).is_file());
}

#[cfg(target_os = "macos")]
#[test]
fn unexpected_guest_setup_merge_entry_is_retained_and_named() {
    let fixture = Fixture::new(None);
    let stage = fixture.worktree.canonical_path.join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_TEST_SUFFIX
    ));
    fs::create_dir(&stage).expect("stage directory");
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"").expect("building marker");
    fs::write(stage.join("unexpected"), b"retained").expect("unexpected entry");
    let error = NativeSessionBackend
        .recover(&stopping_recovery_record(&fixture), RunAttempt::new(1))
        .expect_err("unexpected stage entry");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("expected teardown residue");
    };
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].kind, ResidueKind::Overlay);
    assert_eq!(residue[0].identifier, stage.join("unexpected").display().to_string());
    assert!(stage.join("unexpected").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn symlink_in_guest_setup_merge_is_retained_and_named() {
    let fixture = Fixture::new(None);
    let stage = fixture.worktree.canonical_path.join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_TEST_SUFFIX
    ));
    fs::create_dir(&stage).expect("stage directory");
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"").expect("building marker");
    let link = stage.join(git_engine::GUEST_SETUP_MERGE_NEXT);
    std::os::unix::fs::symlink(fixture._root.path(), &link).expect("stage symlink");
    let error = NativeSessionBackend
        .recover(&stopping_recovery_record(&fixture), RunAttempt::new(1))
        .expect_err("symlink stage entry");
    let Error::MicroVmTeardown { residue, .. } = error else {
        panic!("expected teardown residue");
    };
    assert_eq!(residue.len(), 1);
    assert_eq!(residue[0].kind, ResidueKind::Overlay);
    assert_eq!(residue[0].identifier, link.display().to_string());
    assert!(link.symlink_metadata().expect("retained link").file_type().is_symlink());
}

#[cfg(target_os = "macos")]
#[test]
fn live_vm_proof_preserves_guest_setup_merge_stage() {
    let fixture = Fixture::new(None);
    let stage = fixture.worktree.canonical_path.join(format!(
        "{}{}",
        git_engine::GUEST_SETUP_MERGE_STAGE_PREFIX,
        GUEST_SETUP_STAGE_TEST_SUFFIX
    ));
    fs::create_dir(&stage).expect("stage directory");
    fs::write(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING), b"").expect("building marker");
    let mut record = stopping_recovery_record(&fixture);
    record.process_identity = serde_json::json!({
        "session_id": record.session.session_id.as_str(),
        "run_fence": FENCE,
        "backend": agents::microvm::session::live_process_identity_for_test()
            .expect("live process identity"),
    })
    .to_string();
    assert!(matches!(
        NativeSessionBackend.recover(&record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(stage.join(git_engine::GUEST_SETUP_MERGE_BUILDING).exists());
}

#[tokio::test]
async fn fenced_owner_cannot_launch_after_preparing_record() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let (_lease, worktree_handle) = contained_service(&fixture);
    let cli_layer_path = fixture._root.path().join("codex-layer");
    fs::write(&cli_layer_path, ON_DEMAND_CLI_LAYER_BYTES).expect("codex layer");
    let cli_layer = GuestLayerDisk::new(
        CONTAINED_GUEST_PROGRAM.to_owned(),
        cli_layer_path,
        sha2::Sha256::digest(ON_DEMAND_CLI_LAYER_BYTES).into(),
        ON_DEMAND_CLI_LAYER_BYTES.len() as u64,
    );
    let context = RunContext {
        run_id,
        attempt: RunAttempt::new(RECOVERY_ATTEMPT),
        account_lease: None,
        egress_account_id: None,
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(RejectRunStartFence { run_id }),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("bounded task input"),
            Vec::new(),
        )
        .expect("task input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: GuestLaunchProfile {
                arguments: vec![CODEX_GUEST_OVERRIDE.to_owned()],
                ..contained_guest_launch()
            },
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: None,
        environment: None,
        restored_environment_key: None,
    };
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts.with_layers(vec![cli_layer]),
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    let result = runner.start(context).await;
    let error = result.err().expect("fenced launch refusal");
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } }
    ));
    let log = fixture.log.lock().expect("log");
    assert!(!log.is_empty());
    assert!(!log.contains(&"launch"));
    assert_eq!(fixture.records.lock().expect("records").len(), 1);
}

fn persisted_worktree_identity(identity: &AgentWorktreeIdentity) -> String {
    serde_json::to_string(identity).expect("persisted worktree identity")
}

#[test]
fn native_recovery_reclaims_only_proven_preparing_scratch() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let base_digest = sha2::Sha256::digest(BASE_BYTES).into();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), base_digest),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    write_scratch_usage(&scratch.scratch_path(), EXT4_BLOCK_COUNT);
    let scratch_path = fixture._root.path().join("scratch").join(id.as_str()).join("scratch.raw");
    let record = MicroVmRecord {
        session: fixture.spec.description().clone(),
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(scratch_path.is_file());
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!scratch_path.exists());
    drop(scratch);
}

#[test]
fn native_recovery_reclaims_legacy_preparing_scratch() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let record = MicroVmRecord {
        session: fixture.spec.description().clone(),
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: fixture.worktree.admin_identity.clone(),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(scratch_path.is_file());
    let mut forged = record.clone();
    forged.worktree_identity = format!("wrong-{}", fixture.worktree.admin_identity);
    assert!(matches!(
        NativeSessionBackend.recover(&forged, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(scratch_path.is_file());
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!scratch_path.exists());
    drop(scratch);
}

#[test]
fn preparing_recovery_reclaims_blank_scratch_without_residue() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let record = MicroVmRecord {
        session: fixture.spec.description().clone(),
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(scratch_path.is_file());
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert_eq!(report.scratch_usage, ScratchUsage::Measured(0));
    assert!(report.overlay_removed);
    assert!(report.residue.is_empty());
    assert!(!scratch_path.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_recovery_requires_exited_host_before_reclaiming_scratch() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let mut description = fixture.spec.description().clone();
    description.state = MicroVmState::Ready;
    let mut record = MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(scratch_path.is_file());
    assert!(matches!(
        NativeSessionBackend.recover(&record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(scratch_path.is_file());
    record.process_identity = serde_json::json!({
        "session_id": id.as_str(),
        "run_fence": FENCE,
        "backend": format!("pid:{}", std::process::id()),
    })
    .to_string();
    assert!(matches!(
        NativeSessionBackend.recover(&record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(scratch_path.is_file());
    record.session.state = MicroVmState::Preparing;
    assert!(matches!(
        NativeSessionBackend.recover(&record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { .. })
    ));
    assert!(scratch_path.is_file());
    record.session.state = MicroVmState::Ready;
    let mut child = std::process::Command::new("/usr/bin/true").spawn().expect("child");
    let exited_pid = child.id();
    assert!(child.wait().expect("child exit").success());
    record.process_identity = serde_json::json!({
        "session_id": id.as_str(),
        "run_fence": FENCE,
        "backend": format!("pid:{exited_pid}"),
    })
    .to_string();
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert_eq!(report.scratch_usage, ScratchUsage::Measured(0));
    assert!(report.guest_stopped);
    assert!(report.overlay_removed);
    assert!(!scratch_path.exists());
}

#[test]
fn preparing_recovery_reports_zero_superblock_with_data_as_unavailable_usage() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let mut disk = scratch.scratch_device().file().try_clone().expect("scratch disk");
    disk.seek(SeekFrom::Start(SCRATCH_BYTES - 1)).expect("end of scratch");
    disk.write_all(&[1]).expect("write outside superblock");
    let record = MicroVmRecord {
        session: fixture.spec.description().clone(),
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert_eq!(report.scratch_usage, ScratchUsage::Unavailable);
    assert!(report.residue.is_empty());
    assert!(report.overlay_removed);
    assert!(!scratch_path.exists());
}

#[cfg(target_os = "macos")]
fn exited_process_identity(id: &MicroVmSessionId, _root: &Path) -> String {
    let mut child = Command::new("/usr/bin/true").spawn().expect("recovery process");
    let pid = child.id();
    assert!(child.wait().expect("recovery process exit").success());
    serde_json::json!({
        "session_id": id.as_str(),
        "run_fence": FENCE,
        "backend": format!("pid:{pid}"),
    })
    .to_string()
}

#[cfg(target_os = "linux")]
fn exited_process_identity(id: &MicroVmSessionId, root: &Path) -> String {
    let runtime = root.join(&id.as_str()[..SESSION_DIRECTORY_ID_BYTES]);
    fs::create_dir(&runtime).expect("runtime directory");
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).expect("runtime mode");
    let pid = std::process::id();
    let ticks = proc_start_ticks(pid);
    let other_pid = pid.checked_add(1).expect("sidecar pid");
    let mut identity: serde_json::Value =
        serde_json::from_str(&recovery_identity(id, pid, ticks, other_pid, ticks, &runtime))
            .expect("recovery identity");
    let mut backend: serde_json::Value =
        serde_json::from_str(identity["backend"].as_str().expect("backend identity"))
            .expect("backend proof");
    backend["boot_id"] = serde_json::json!("different-boot-id");
    identity["backend"] = serde_json::json!(backend.to_string());
    identity.to_string()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn native_recovery_imports_guest_commit_before_reclaiming_scratch() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let path = &fixture.worktree.canonical_path;
    git_engine::stage_microvm_worktree_gitdir(path).expect("stage guest gitdir");
    let staged = path.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    fs::write(staged.join("config"), "[core]\n\trepositoryformatversion = 0\n\tbare = true\n")
        .expect("guest bare config");
    let guest = Repository::open_bare(&staged).expect("guest repository");
    let parent = guest.head().expect("guest head").peel_to_commit().expect("parent commit");
    let mut index = guest.index().expect("guest index");
    let tree_id = index.write_tree().expect("guest tree");
    let tree = guest.find_tree(tree_id).expect("guest tree object");
    let author = Signature::now("Recovery", "recovery@example.test").expect("author");
    let guest_head = guest
        .commit(Some("HEAD"), &author, &author, "guest commit", &tree, &[&parent])
        .expect("guest commit");
    let parent_head = parent.id();
    drop(tree);
    drop(parent);
    drop(guest);
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let mut description = fixture.spec.description().clone();
    description.state = MicroVmState::Ready;
    let record = MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: exited_process_identity(&id, fixture._root.path()),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(staged.is_dir());
    assert!(scratch_path.is_file());
    let mut forged = record.clone();
    let mut displaced = fixture.worktree.clone();
    displaced.canonical_path = fixture._root.path().join("checkout");
    forged.worktree_identity = persisted_worktree_identity(&displaced);
    assert!(matches!(
        NativeSessionBackend.recover(&forged, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty()
    ));
    assert!(staged.is_dir());
    assert!(scratch_path.is_file());
    assert_eq!(
        Repository::open(path).expect("host repository").head().expect("host head").target(),
        Some(parent_head)
    );
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recovery");
    assert!(report.residue.is_empty());
    assert_eq!(
        Repository::open(path).expect("host repository").head().expect("host head").target(),
        Some(guest_head)
    );
    assert!(!staged.exists());
    assert!(!scratch_path.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn booting_without_persisted_identity_fails_closed() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let mut description = fixture.spec.description().clone();
    description.state = MicroVmState::Booting;
    let record = MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: format!("session:{id}"),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(matches!(
        NativeSessionBackend.recover(&record, RunAttempt::new(1)),
        Err(Error::MicroVmTeardown { ref residue, .. }) if !residue.is_empty()
    ));
    assert!(scratch_path.exists());
}

#[tokio::test]
async fn dropping_start_while_record_transition_pends_settles_failed_and_discards_scratch() {
    let fixture = Fixture::new(Some(Failure::PendingBooting));
    let records = Arc::clone(&fixture.records);
    let log = Arc::clone(&fixture.log);
    let scratch = fixture
        ._root
        .path()
        .join("scratch")
        .join(fixture.spec.description().session_id.as_str())
        .join("scratch.raw");
    let task = tokio::spawn(MicroVmSession::start(fixture.spec, fixture.services));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"booting") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("booting pending");
    assert!(scratch.exists());
    task.abort();
    let _ = task.await;
    fixture.resume_record.notify_one();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let settled =
                records.lock().expect("records").iter().any(|row| {
                    row.session.state == MicroVmState::Failed && !row.residue.is_empty()
                });
            if settled && !scratch.exists() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancel cleanup");
    let records = records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, MicroVmState::Failed);
    assert!(records[0].residue.iter().any(|item| item.identifier.contains("startup-cancelled")));
}

#[tokio::test]
async fn selected_cli_profile_needs_ack_and_records_revocation() {
    let mut fixture = Fixture::new(None);
    let secret = b"selected-cli-oauth-test-secret";
    fixture.spec = fixture.spec.with_selected_cli_profile(
        SelectedCliProfile::new("selected-cli".to_owned(), secret.to_vec()).expect("profile"),
    );
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let scratch_path = fixture.records.lock().expect("records")[0].scratch_path.clone();
    assert!(
        !fs::read(&scratch_path)
            .expect("scratch bytes")
            .windows(secret.len())
            .any(|part| part == &secret[..])
    );
    assert!(
        !fs::read(&fixture.base_path)
            .expect("base bytes")
            .windows(secret.len())
            .any(|part| part == &secret[..])
    );
    session.stop(STOP_GRACE).await.expect("stop");
    let frames = fixture.profile_frames.lock().expect("profile frames");
    assert_eq!(frames.len(), 2);
    assert!(frames[0].windows(secret.len()).any(|part| part == &secret[..]));
    assert!(!frames[1].windows(secret.len()).any(|part| part == &secret[..]));
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert!(records[0].oauth_revoked_at_ms.is_some());
}

#[tokio::test]
async fn selected_cli_profile_bad_ack_refuses_ready() {
    let mut fixture = Fixture::new(Some(Failure::BadProfileAck));
    fixture.spec = fixture.spec.with_selected_cli_profile(
        SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
            .expect("profile"),
    );
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestProtocol, .. })
    ));
    let records = fixture.records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_ne!(records[0].session.state, MicroVmState::Ready);
    assert!(records[0].oauth_revoked_at_ms.is_some());
}

#[tokio::test]
async fn startup_settles_record_when_unsettled_lookup_fails_or_misses_record() {
    for unsettled_result in [UnsettledResult::Error, UnsettledResult::Empty] {
        let mut fixture = Fixture::new(Some(Failure::BadProfileAck));
        fixture.spec = fixture.spec.with_selected_cli_profile(
            SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
                .expect("profile"),
        );
        *fixture.unsettled_result.lock().expect("unsettled result") = Some(unsettled_result);
        let result = MicroVmSession::start(fixture.spec, fixture.services).await;
        assert!(result.is_err());
        let log = fixture.log.lock().expect("log");
        let issued = log.iter().position(|entry| *entry == "issue").expect("issued gateway");
        let revoked = log.iter().position(|entry| *entry == "revoke").expect("revoked gateway");
        let stopped = log.iter().position(|entry| *entry == "backend_stop").expect("stopped vm");
        assert_eq!(log.iter().filter(|entry| **entry == "issue").count(), 1);
        assert_eq!(log.iter().filter(|entry| **entry == "revoke").count(), 1);
        assert!(issued < revoked);
        assert!(revoked < stopped);
        let records = fixture.records.lock().expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session.state, MicroVmState::Stopped);
        assert!(records[0].residue.is_empty());
        assert!(records[0].oauth_revoked_at_ms.is_some());
        assert!(!Path::new(&records[0].scratch_path).exists());
    }
}

#[tokio::test]
async fn startup_retains_recorded_scratch_when_both_lookups_fail_or_miss() {
    for lookup_result in [UnsettledResult::Error, UnsettledResult::Empty] {
        let mut fixture = Fixture::new(Some(Failure::BadProfileAck));
        fixture.spec = fixture.spec.with_selected_cli_profile(
            SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
                .expect("profile"),
        );
        *fixture.unsettled_result.lock().expect("unsettled result") = Some(lookup_result);
        *fixture.record_result.lock().expect("record result") = Some(lookup_result);
        let result = MicroVmSession::start(fixture.spec, fixture.services).await;
        assert!(result.is_err());
        let log = fixture.log.lock().expect("log");
        assert_eq!(log.iter().filter(|entry| **entry == "revoke").count(), 1);
        assert_eq!(log.iter().filter(|entry| **entry == "backend_stop").count(), 1);
        drop(log);
        let records = fixture.records.lock().expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].session.state, MicroVmState::Booting);
        assert!(records[0].oauth_revoked_at_ms.is_some());
        assert!(records[0].residue.iter().any(|item| item.kind == ResidueKind::Record));
        assert!(records[0].residue.iter().any(|item| item.kind == ResidueKind::Overlay));
        assert!(Path::new(&records[0].scratch_path).is_file());
    }
}

#[tokio::test]
async fn selected_cli_profile_missing_ack_refuses_ready() {
    let mut fixture = Fixture::new(Some(Failure::NoInstallReply));
    fixture.spec = fixture.spec.with_selected_cli_profile(
        SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
            .expect("profile"),
    );
    let result = MicroVmSession::start(fixture.spec, fixture.services).await;
    assert!(matches!(result, Err(Error::MicroVmFailed { stage: MicroVmStage::Handshake, .. })));
    assert_ne!(fixture.records.lock().expect("records")[0].session.state, MicroVmState::Ready);
    assert!(fixture.log.lock().expect("log").contains(&"backend_stop"));
}

#[tokio::test]
async fn revoke_without_reply_still_stops_backend_without_acknowledgement() {
    let mut fixture = Fixture::new(Some(Failure::NoRevokeReply));
    fixture.spec = fixture.spec.with_selected_cli_profile(
        SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
            .expect("profile"),
    );
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let result = session.stop(STOP_GRACE).await;
    assert!(matches!(result, Err(Error::MicroVmTeardown { .. })));
    assert!(fixture.log.lock().expect("log").contains(&"backend_stop"));
    assert!(fixture.log.lock().expect("log").contains(&"revoke"));
    assert!(fixture.records.lock().expect("records")[0].oauth_revoked_at_ms.is_none());
}

#[tokio::test]
async fn startup_abort_without_revoke_reply_still_stops_backend() {
    let fixture = Fixture::new(Some(Failure::BadInstallAckNoRevokeReply));
    let base_view = Arc::new(());
    let retained_base_view = Arc::downgrade(&base_view);
    fixture.stop_fails.store(true, Ordering::Release);
    let spec = SessionSpec::new(
        fixture.spec.description().clone(),
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        fixture.worktree.clone(),
        fixture._root.path().join("checkout"),
        fixture.artifacts.clone().with_base_view_lease(base_view),
        SessionCapacity::new(fixture.scratch_root.clone(), fixture.limits),
        REVISION,
    )
    .expect("spec with base view lease")
    .with_selected_cli_profile(
        SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
            .expect("profile"),
    );
    let result = MicroVmSession::start(spec, fixture.services).await;
    let error = result.err().expect("startup must fail");
    assert!(matches!(
        error.root_cause(),
        Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        }
    ));
    assert!(matches!(
        error.cleanup(),
        Some(Error::MicroVmTeardown { residue, .. })
            if !residue.is_empty() && residue.iter().any(|item| item.kind == ResidueKind::Socket)
    ));
    assert!(fixture.log.lock().expect("log").contains(&"backend_stop"));
    assert!(fixture.records.lock().expect("records")[0].oauth_revoked_at_ms.is_none());
    assert!(retained_base_view.upgrade().is_some());
}

#[tokio::test]
async fn stale_revoke_ack_does_not_record_acknowledgement() {
    let mut fixture = Fixture::new(Some(Failure::StaleProfileAck));
    fixture.spec = fixture.spec.with_selected_cli_profile(
        SelectedCliProfile::new("selected-cli".to_owned(), b"test-oauth".to_vec())
            .expect("profile"),
    );
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    assert!(matches!(session.stop(STOP_GRACE).await, Err(Error::MicroVmTeardown { .. })));
    assert!(fixture.log.lock().expect("log").contains(&"backend_stop"));
    assert!(fixture.records.lock().expect("records")[0].oauth_revoked_at_ms.is_none());
}

#[tokio::test]
async fn blocking_launch_and_native_io_leave_executor_responsive() {
    let fixture = Fixture::new(Some(Failure::SlowLaunch));
    let log = Arc::clone(&fixture.log);
    let task = tokio::spawn(MicroVmSession::start(fixture.spec, fixture.services));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"launch") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("launch started");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!task.is_finished());
    let (session, _events) = task.await.expect("task").expect("start");
    session.stop(STOP_GRACE).await.expect("stop");

    let fixture = Fixture::new(Some(Failure::SlowStdin));
    let log = Arc::clone(&fixture.log);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let session = Arc::new(session);
    let writer = Arc::clone(&session);
    let task = tokio::spawn(async move { writer.write_stdin(b"input").await });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"slow_stdin") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("stdin started");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!task.is_finished());
    task.await.expect("write task").expect("write");
    session.stop(STOP_GRACE).await.expect("stop");

    let fixture = Fixture::new(Some(Failure::SlowMcp));
    let log = Arc::clone(&fixture.log);
    let run_id = fixture.spec.description().run_id;
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let session = Arc::new(session);
    let opener = Arc::clone(&session);
    let task = tokio::spawn(async move {
        opener
            .open_host_mcp_channel(
                run_id,
                RepositoryLeaseFence::new(FENCE).expect("fence"),
                agents::microvm::backend::RELAY_PORT,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"slow_mcp") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("mcp started");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!task.is_finished());
    let channel = task.await.expect("mcp task").expect("mcp");
    let task = tokio::spawn(async move { channel.write(b"mcp request").await });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"mcp_write") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("mcp write started");
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!task.is_finished());
    task.await.expect("mcp write task").expect("mcp write");
    session.stop(STOP_GRACE).await.expect("stop");
}

fn subscription_command(program: &'static str, environment: &[(&str, &str)]) -> GuestCommandSpec {
    let input = AgentRunInput::new(
        BoundedText::new(CONTAINED_TASK.to_owned()).expect("task text"),
        Vec::new(),
    )
    .expect("task input");
    GuestCommandSpec {
        program,
        arguments: vec!["exec".to_owned()],
        environment: environment
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        stdin: guest_stdin_bytes(&input).expect("guest stdin"),
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input,
        resume_session: None,
    }
}

#[test]
fn codex_subscription_rewrites_profile_and_drops_host_egress_account() {
    let command = subscription_command(
        "/bin/codex",
        &[
            ("CODEX_HOME", "/host/codex"),
            ("GITVANE_EGRESS_ACCOUNT_ID", "00000000-0000-0000-0000-000000000075"),
        ],
    );
    let guest = guest_subscription_command(&command, "codex").expect("guest command");
    assert_eq!(
        guest.environment,
        vec![
            ("CODEX_HOME".to_owned(), "/run/gitvane/codex".to_owned()),
            (
                "CODEX_REFRESH_TOKEN_URL_OVERRIDE".to_owned(),
                "http://127.0.0.1:43175/codex-auth/00000000-0000-0000-0000-000000000075/oauth/token"
                    .to_owned(),
            ),
            ("CODEX_CA_CERTIFICATE".to_owned(), "/run/gitvane/egress-ca.pem".to_owned()),
        ]
    );
}

#[test]
fn codex_subscription_refuses_invalid_refresh_account() {
    let command = subscription_command(
        "/bin/codex",
        &[("CODEX_HOME", "/host/codex"), ("GITVANE_EGRESS_ACCOUNT_ID", "../other-account")],
    );
    assert!(matches!(
        guest_subscription_command(&command, "codex"),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
        })
    ));
}

#[test]
fn claude_subscription_rewrites_profile_and_preserves_guest_egress_url() {
    let base_url = "http://127.0.0.1:43175/anthropic/00000000-0000-0000-0000-000000000075";
    let command = subscription_command(
        "/bin/claude",
        &[
            ("CLAUDE_CONFIG_DIR", "/host/claude"),
            ("GITVANE_EGRESS_ACCOUNT_ID", "00000000-0000-0000-0000-000000000075"),
            ("ANTHROPIC_BASE_URL", base_url),
        ],
    );
    let guest = guest_subscription_command(&command, "claude").expect("guest command");
    assert_eq!(
        guest.environment,
        vec![
            ("CLAUDE_CONFIG_DIR".to_owned(), "/run/gitvane/claude".to_owned()),
            ("ANTHROPIC_BASE_URL".to_owned(), base_url.to_owned()),
        ]
    );
}

#[test]
fn subscription_refuses_unexpected_environment_key_at_preflight() {
    let command = subscription_command(
        "/bin/codex",
        &[
            ("CODEX_HOME", "/host/codex"),
            ("GITVANE_EGRESS_ACCOUNT_ID", "00000000-0000-0000-0000-000000000075"),
            ("PATH", "/host/bin"),
        ],
    );
    assert!(matches!(
        guest_subscription_command(&command, "codex"),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
        })
    ));
}

#[test]
fn subscription_refuses_duplicate_environment_key_at_preflight() {
    let command = subscription_command(
        "/bin/codex",
        &[("CODEX_HOME", "/host/codex"), ("CODEX_HOME", "/host/second")],
    );
    assert!(matches!(
        guest_subscription_command(&command, "codex"),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
        })
    ));
}

#[tokio::test]
async fn subscription_runner_installs_profile_and_maps_cli_to_guest_tmpfs() {
    let fixture = Fixture::new(None);
    const LAYER_BYTES: &[u8] = b"subscription codex layer";
    const TOOLCHAIN_BYTES: &[u8] = b"subscription rust layer";
    const CONFLICT_BLOB_BYTE: u8 = b'x';
    const STAGED_BUNDLE_MODE: u32 = 0o444;
    const FILE_PERMISSION_MASK: u32 = 0o777;
    let layer_path = fixture._root.path().join("codex-layer");
    fs::write(&layer_path, LAYER_BYTES).expect("codex layer");
    let toolchain_path = fixture._root.path().join("rust-layer");
    fs::write(&toolchain_path, TOOLCHAIN_BYTES).expect("toolchain layer");
    let toolchain_digest = format!("sha256:{:x}", sha2::Sha256::digest(TOOLCHAIN_BYTES));
    let toolchain_layer = GuestLayerDisk::new(
        "rust-toolchain".to_owned(),
        toolchain_path,
        sha2::Sha256::digest(TOOLCHAIN_BYTES).into(),
        TOOLCHAIN_BYTES.len() as u64,
    );
    let artifacts = fixture.artifacts.clone().with_layers(vec![GuestLayerDisk::new(
        "codex".to_owned(),
        layer_path,
        sha2::Sha256::digest(LAYER_BYTES).into(),
        LAYER_BYTES.len() as u64,
    )]);
    let credential = b"selected-run-credential";
    let selected_account =
        AccountId::try_from("00000000-0000-0000-0000-000000000075".to_owned()).expect("account id");
    let mut guest_reply = guest_frame(GUEST_ACK);
    let mut output_frame = vec![1];
    output_frame.extend_from_slice(CLI_OUTPUT);
    const { assert!(CLI_FRAME_BURST > SESSION_EVENT_QUEUE_CAPACITY) };
    for _ in 0..CLI_FRAME_BURST {
        guest_reply.extend_from_slice(&guest_frame(&output_frame));
    }
    guest_reply.extend_from_slice(&guest_frame(CLI_EXIT));
    *fixture.doorbell_reply.lock().expect("guest reply") = guest_reply;
    let requests = Arc::clone(&fixture.doorbell_requests);
    let log = Arc::clone(&fixture.log);
    let stdin_closes = Arc::clone(&fixture.stdin_closes);
    let (_lease, worktree_handle) = contained_service(&fixture);
    let input = AgentRunInput::new(
        BoundedText::new(CONTAINED_TASK.to_owned()).expect("bounded task input"),
        Vec::new(),
    )
    .expect("task input")
    .with_conflict_bundle(
        ConflictAgentBundle::seal(
            ConflictAgentNodeIdentity {
                stack_id: StackId::new("stack-2074".to_owned()),
                operation_id: StackOperationId::new("operation-2074".to_owned()),
                branch_name: "feature/conflict".to_owned(),
            },
            vec![ConflictAgentPath {
                path: "src/lib.rs".to_owned(),
                stages: ConflictAgentStages {
                    ancestor: Some(ConflictBlob {
                        oid: "ancestor".to_owned(),
                        mode: 0o100644,
                        content: vec![CONFLICT_BLOB_BYTE; MAX_INPUT_BYTES + 1],
                    }),
                    ours: None,
                    theirs: None,
                },
            }],
        )
        .expect("conflict bundle"),
    );
    let bundle_reference =
        describe_conflict_bundle(input.conflict_bundle().expect("bundle")).expect("reference");
    assert!(bundle_reference.bytes > MAX_INPUT_BYTES);
    let session_id =
        CliSessionId::new("550e8400-e29b-41d4-a716-446655440000".to_owned()).expect("CLI session");
    let request = AgentLaunchRequest::new(
        input.clone(),
        vec![contained_model()],
        vec![
            ("CODEX_HOME".to_owned(), "/run/gitvane/codex".to_owned()),
            ("GITVANE_EGRESS_ACCOUNT_ID".to_owned(), selected_account.as_str().to_owned()),
        ],
    )
    .expect("launch request");
    let guest_command = CodexDriver::new(contained_model(), None)
        .resume_session(&session_id, &AgentResumeRequest::new(request))
        .await
        .expect("resume command");
    assert_eq!(guest_command.stdin_mode, GuestStdinMode::ClosedAfterPayload);
    let bounded_stdin = guest_command.stdin.clone();
    assert!(bounded_stdin.len() < MAX_INPUT_BYTES);
    let launched_stdin: serde_json::Value =
        serde_json::from_slice(&bounded_stdin).expect("guest stdin json");
    let launched_reference: ConflictBundleFile =
        serde_json::from_value(launched_stdin["conflictBundleFile"].clone())
            .expect("launched bundle reference");
    let expected_command = GuestCommandSpec {
        program: "/bin/codex",
        arguments: vec![
            "-c".to_owned(),
            format!(
                "openai_base_url=\"https://127.0.0.1:43176/chatgpt/{}/backend-api/codex\"",
                selected_account.as_str()
            ),
            "-c".to_owned(),
            format!(
                "chatgpt_base_url=\"https://127.0.0.1:43176/chatgpt/{}/backend-api\"",
                selected_account.as_str()
            ),
            "-c".to_owned(),
            "model_provider=\"gitvane_http\"".to_owned(),
            "-c".to_owned(),
            format!(
                "model_providers.gitvane_http={{name=\"OpenAI\",base_url=\"https://127.0.0.1:43176/chatgpt/{}/backend-api/codex\",wire_api=\"responses\",requires_openai_auth=true,supports_websockets=false,supports_standalone_web_search=true,http_headers={{version=\"0.157.0\"}}}}",
                selected_account.as_str()
            ),
            "-c".to_owned(),
            "approval_policy=\"never\"".to_owned(),
            "-c".to_owned(),
            "features.apps=false".to_owned(),
            "-c".to_owned(),
            format!(
                "sandbox_workspace_write.writable_roots=[\"{SHARE_MOUNT_POINT}/{MICROVM_WORKTREE_GIT_DIRECTORY}\"]"
            ),
            "-c".to_owned(),
            "mcp_servers.gitvane.command=\"/bin/gitvane-mcp-relay\"".to_owned(),
            "-c".to_owned(),
            "mcp_servers.gitvane.args=[]".to_owned(),
            "exec".to_owned(),
            "--json".to_owned(),
            "--model".to_owned(),
            CONTAINED_MODEL.to_owned(),
            "--sandbox".to_owned(),
            "workspace-write".to_owned(),
            CODEX_GUEST_OVERRIDE.to_owned(),
            "-".to_owned(),
        ],
        environment: vec![
            ("CODEX_HOME".to_owned(), "/run/gitvane/codex".to_owned()),
            (STAGED_CONFLICT_BUNDLE_PATH_ENV.to_owned(), launched_reference.path.clone()),
            (
                "CODEX_REFRESH_TOKEN_URL_OVERRIDE".to_owned(),
                format!(
                    "http://127.0.0.1:43175/codex-auth/{}/oauth/token",
                    selected_account.as_str()
                ),
            ),
            ("CODEX_CA_CERTIFICATE".to_owned(), "/run/gitvane/egress-ca.pem".to_owned()),
            ("PATH".to_owned(), "/run/gitvane/layers/rust-toolchain/bin:/bin".to_owned()),
        ],
        stdin: bounded_stdin.clone(),
        stdin_mode: GuestStdinMode::ClosedAfterPayload,
        input: input.clone(),
        resume_session: Some(session_id),
    };
    let expected = agents::microvm::task_protocol::encode_cli_request(
        &expected_command,
        RUNTIME,
        agents::MAX_WORKER_OUTPUT_UPDATES,
        true,
    )
    .expect("resume request");
    let mut command = guest_command;
    command.environment[0].1 = fixture._root.path().join("host-profile").display().to_string();
    let cache = Arc::new(AgentEnvironmentCache::open(fixture._root.path()).expect("cache"));
    let snapshot_key = "a".repeat(64);
    let context = RunContext {
        run_id: fixture.spec.description().run_id,
        attempt: RunAttempt::new(1),
        account_lease: Some(AccountLease {
            run_id: fixture.spec.description().run_id,
            account_id: selected_account.clone(),
            generation: 1,
        }),
        egress_account_id: Some(selected_account.clone()),
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input,
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: GuestLaunchProfile {
                arguments: vec![CODEX_GUEST_OVERRIDE.to_owned()],
                ..contained_guest_launch()
            },
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: Some(LaneLaunch::Subscription(command)),
        guest_mcp: None,
        environment: Some(AgentEnvironmentRun {
            snapshot_key: snapshot_key.clone(),
            setup: vec![AgentEnvironmentCommand {
                executable: "true".to_owned(),
                args: Vec::new(),
            }],
            setup_network: vec![SETUP_ALLOWED_HOST.to_owned()],
            agent_network: vec!["api.github.com".to_owned()],
            toolchain_layers: vec![toolchain_digest.clone()],
            cli_layers: Vec::new(),
            prepared_key: None,
            cache: Arc::clone(&cache),
            staged_inputs: Some(
                tempfile::Builder::new()
                    .prefix(".gitvane-setup-")
                    .tempdir_in(&fixture.worktree.canonical_path)
                    .expect("stage"),
            ),
        }),
        restored_environment_key: None,
    };
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::new(FakeGateway {
            log: Arc::clone(&fixture.log),
            request_failure: false,
            expected_account: context.egress_account_id.clone(),
        }),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let layer_loads = Arc::new(AtomicUsize::new(0));
    let load_count = Arc::clone(&layer_loads);
    let expected_digest = toolchain_digest.clone();
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        services,
    )
    .expect("runner")
    .with_selected_cli_profile(Arc::new(move |_run_id, account_id| {
        assert_eq!(account_id, Some(selected_account.clone()));
        let bytes = credential.to_vec();
        Box::pin(async move { SelectedCliProfile::new("codex".to_owned(), bytes) })
    }))
    .with_layer_loader(Arc::new(move |selector| {
        assert_eq!(selector, expected_digest);
        load_count.fetch_add(1, Ordering::SeqCst);
        let layer = toolchain_layer.clone();
        Box::pin(async move { Ok(layer) })
    }));
    let handle = runner.start(context).await.expect("run start");
    let staged_name = Path::new(&launched_reference.path).file_name().expect("staged name");
    let physical_capacity = conflict_bundle_scratch_bytes(SCRATCH_BYTES, bundle_reference.bytes)
        .expect("snapshot capacity");
    {
        let records = fixture.records.lock().expect("session records");
        assert_eq!(records.len(), 1);
        let physical_bytes =
            fs::metadata(&records[0].scratch_path).expect("physical scratch").len();
        assert_eq!(physical_bytes, physical_capacity);
        assert!(physical_bytes > SCRATCH_BYTES + bundle_reference.bytes as u64);
    }
    assert!(staged_name.to_string_lossy().starts_with(STAGED_CONFLICT_BUNDLE_FILE_PREFIX));
    let staged_bundle = fixture.worktree.canonical_path.join(staged_name);
    let staged_bytes = fs::read(&staged_bundle).expect("staged bundle from launch");
    assert_eq!(staged_bytes.len(), bundle_reference.bytes);
    assert_eq!(format!("{:x}", sha2::Sha256::digest(&staged_bytes)), bundle_reference.sha256);
    assert_eq!(
        fs::metadata(&staged_bundle).expect("staged metadata").permissions().mode()
            & FILE_PERMISSION_MASK,
        STAGED_BUNDLE_MODE
    );
    assert_eq!(layer_loads.load(Ordering::SeqCst), 1);
    {
        let profiles = fixture.profile_frames.lock().expect("profile frames");
        assert_eq!(profiles.len(), 1);
        assert!(profiles[0].len() >= credential.len());
        assert!(profiles[0].windows(credential.len()).any(|part| part == credential));
    }
    let sent = requests.lock().expect("requests").clone();
    assert_eq!(sent.len(), 2);
    assert_stdin_closed_after_cli_launch(&log, &stdin_closes, sent.len());
    let setup_command =
        agents::microvm::task_protocol::supported_executable(Path::new("/bin/true"))
            .expect("setup command");
    assert_eq!(sent[0][GUEST_REQUEST_COMMAND_INDEX], setup_command);
    assert_eq!(sent[0][GUEST_REQUEST_WORKSPACE_INDEX], GUEST_REQUEST_SETUP_MODE);
    assert_eq!(sent[1][GUEST_REQUEST_WORKSPACE_INDEX], GUEST_REQUEST_AGENT_OVERLAY_MODE);
    assert_eq!(sent[1], expected);
    let key = AgentEnvironmentRun {
        snapshot_key,
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: vec![toolchain_digest],
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::clone(&cache),
        staged_inputs: None,
    }
    .with_guest_artifacts(
        GuestArchitecture::X86_64,
        sha2::Sha256::digest(BASE_BYTES).into(),
        &[
            ("codex".to_owned(), sha2::Sha256::digest(LAYER_BYTES).into()),
            ("rust-toolchain".to_owned(), sha2::Sha256::digest(TOOLCHAIN_BYTES).into()),
        ],
    )
    .expect("guest key")
    .with_scratch_capacity(physical_capacity)
    .snapshot_key;
    assert!(cache.setup_recorded(&key).expect("setup key"));
    assert_eq!(cache.last_setup_skipped(&key).expect("setup decision"), Some(false));
    {
        let policy_log = log.lock().expect("log");
        assert_eq!(policy_log.iter().filter(|entry| **entry == "setup_policy").count(), 1);
        assert_eq!(policy_log.iter().filter(|entry| **entry == "agent_policy").count(), 1);
        let setup_position =
            policy_log.iter().position(|entry| *entry == "setup_policy").expect("setup policy");
        let agent_position =
            policy_log.iter().position(|entry| *entry == "agent_policy").expect("agent policy");
        assert!(setup_position < agent_position);
    }
    assert!(!log.lock().expect("log").contains(&"stdin"));
    tokio::time::sleep(QUEUE_FILL_WAIT).await;
    let mut output = handle.take_output().await.expect("output");
    for _ in 0..CLI_FRAME_BURST {
        let frame = tokio::time::timeout(CONTAINED_WAIT, output.recv())
            .await
            .expect("CLI output deadline")
            .expect("CLI output read");
        assert!(
            matches!(frame, Some(RunnerOutputFrame::Stdout(bytes)) if bytes.as_slice() == CLI_OUTPUT)
        );
    }
    let terminal = tokio::time::timeout(CONTAINED_WAIT, output.recv())
        .await
        .expect("CLI terminal deadline")
        .expect("CLI terminal read");
    assert!(matches!(
        terminal,
        Some(RunnerOutputFrame::Terminal(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: SUCCESS_EXIT_CODE }
        ))))
    ));
    {
        let log = log.lock().expect("log");
        let closed = log.iter().position(|entry| *entry == "close_stdin").expect("stdin closed");
        let read =
            log.iter().position(|entry| *entry == "cli_output_read").expect("CLI output read");
        assert!(closed < read);
    }
    runner.stop(&handle).await.expect("stop");
    assert!(!staged_bundle.exists());
}

#[tokio::test]
async fn non_subscription_runner_passes_toolchain_path_to_setup_and_agent() {
    const LAYER_BYTES: &[u8] = b"offline toolchain layer";
    let fixture = Fixture::new(None);
    let layer_path = fixture._root.path().join("offline-layer");
    fs::write(&layer_path, LAYER_BYTES).expect("layer");
    let layer_digest = sha2::Sha256::digest(LAYER_BYTES);
    let layer_selector = format!("sha256:{layer_digest:x}");
    let layer = GuestLayerDisk::new(
        "rust-toolchain".to_owned(),
        layer_path,
        layer_digest.into(),
        LAYER_BYTES.len() as u64,
    );
    let artifacts = fixture.artifacts.clone().with_layers(vec![layer]);
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&guest_frame(&[GUEST_EXIT_KIND, 0, 0, 0, 0, SETUP_SUCCESS_CODE]));
    *fixture.doorbell_reply.lock().expect("reply") = reply;
    let requests = Arc::clone(&fixture.doorbell_requests);
    let (_lease, worktree_handle) = contained_service(&fixture);
    let cache = Arc::new(AgentEnvironmentCache::open(fixture._root.path()).expect("cache"));
    let snapshot_key = "c".repeat(64);
    let context = RunContext {
        run_id: fixture.spec.description().run_id,
        attempt: RunAttempt::new(1),
        account_lease: None,
        egress_account_id: None,
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("text"),
            Vec::new(),
        )
        .expect("input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: GuestLaunchProfile {
                program: OVERRIDE_GUEST_PROGRAM.to_owned(),
                arguments: vec![OVERRIDE_GUEST_ARGUMENT.to_owned()],
                environment_names: vec![OVERRIDE_GUEST_ENVIRONMENT.to_owned()],
            },
            environment: vec![(
                OsString::from(OVERRIDE_GUEST_ENVIRONMENT),
                OsString::from(OVERRIDE_GUEST_VALUE),
            )],
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: None,
        environment: Some(AgentEnvironmentRun {
            snapshot_key: snapshot_key.clone(),
            setup: vec![AgentEnvironmentCommand {
                executable: "true".to_owned(),
                args: Vec::new(),
            }],
            setup_network: Vec::new(),
            agent_network: Vec::new(),
            toolchain_layers: vec![layer_selector.clone()],
            cli_layers: Vec::new(),
            prepared_key: None,
            cache: Arc::clone(&cache),
            staged_inputs: Some(
                tempfile::Builder::new().prefix(".gitvane-setup-").tempdir().expect("stage"),
            ),
        }),
        restored_environment_key: None,
    };
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    let handle = runner.start(context).await.expect("non-subscription run with layer");
    {
        let sent = requests.lock().expect("requests");
        assert_eq!(sent.len(), 2);
        let path = b"/run/gitvane/layers/rust-toolchain/bin:/bin";
        assert!(sent[0].windows(path.len()).any(|part| part == path));
        assert!(sent[1].windows(path.len()).any(|part| part == path));
        assert_eq!(sent[1][GUEST_REQUEST_WORKSPACE_INDEX], GUEST_REQUEST_AGENT_OVERLAY_MODE);
        assert_eq!(
            sent[1][GUEST_REQUEST_COMMAND_INDEX],
            agents::microvm::task_protocol::supported_executable(Path::new("/bin/claude"))
                .expect("guest override command")
        );
        assert!(sent[1].windows(b"--output-format".len()).any(|part| part == b"--output-format"));
        assert!(
            sent[1].windows(CONTAINED_TASK.len()).any(|part| part == CONTAINED_TASK.as_bytes())
        );
        assert!(
            sent[1]
                .windows(OVERRIDE_GUEST_ARGUMENT.len())
                .any(|part| { part == OVERRIDE_GUEST_ARGUMENT.as_bytes() })
        );
        assert!(
            sent[1]
                .windows(OVERRIDE_GUEST_VALUE.len())
                .any(|part| { part == OVERRIDE_GUEST_VALUE.as_bytes() })
        );
    }
    let key = AgentEnvironmentRun {
        snapshot_key,
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: vec![layer_selector],
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::clone(&cache),
        staged_inputs: None,
    }
    .with_guest_artifacts(
        GuestArchitecture::X86_64,
        sha2::Sha256::digest(BASE_BYTES).into(),
        &[("rust-toolchain".to_owned(), layer_digest.into())],
    )
    .expect("guest key")
    .with_scratch_capacity(SCRATCH_BYTES)
    .snapshot_key;
    assert!(cache.setup_recorded(&key).expect("setup key"));
    runner.stop(&handle).await.expect("stop");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreChangeKind {
    None,
    Evict,
    Corrupt,
    LateCorrupt,
    Republish,
}

async fn launch_with_published_setup_image(change: RestoreChangeKind) {
    const SETUP_MARKER_OFFSET: usize = 0;
    const SETUP_MARKER_BYTE: u8 = b'!';
    let architecture =
        shared_types::microvm::host_guest_architecture().expect("supported host architecture");
    let fixture = Fixture::new(None);
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&guest_frame(&[GUEST_EXIT_KIND, 0, 0, 0, 0, SETUP_SUCCESS_CODE]));
    *fixture.doorbell_reply.lock().expect("reply") = reply;
    let requests = Arc::clone(&fixture.doorbell_requests);
    let (_lease, worktree_handle) = contained_service(&fixture);
    let cache = Arc::new(AgentEnvironmentCache::open(fixture._root.path()).expect("cache"));
    let snapshot_key = AgentEnvironmentRun {
        snapshot_key: "d".repeat(64),
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: Vec::new(),
        cli_layers: Vec::new(),
        prepared_key: None,
        cache: Arc::clone(&cache),
        staged_inputs: None,
    }
    .with_scratch_capacity(SCRATCH_BYTES)
    .snapshot_key;
    let image = fixture._root.path().join("recorded-setup.img");
    let mut bytes = vec![0; SCRATCH_BYTES as usize];
    let superblock = EXT4_SUPERBLOCK_OFFSET as usize;
    bytes[SETUP_MARKER_OFFSET] = SETUP_MARKER_BYTE;
    bytes[superblock + EXT4_BLOCK_COUNT_OFFSET as usize
        ..superblock + EXT4_BLOCK_COUNT_OFFSET as usize + std::mem::size_of::<u32>()]
        .copy_from_slice(&EXT4_BLOCK_COUNT.to_le_bytes());
    bytes[superblock + EXT4_FREE_COUNT_OFFSET as usize
        ..superblock + EXT4_FREE_COUNT_OFFSET as usize + std::mem::size_of::<u32>()]
        .copy_from_slice(&EXT4_BLOCK_COUNT.to_le_bytes());
    bytes[superblock + EXT4_MAGIC_OFFSET as usize
        ..superblock + EXT4_MAGIC_OFFSET as usize + EXT4_MAGIC.len()]
        .copy_from_slice(&EXT4_MAGIC);
    let blank = vec![0; SCRATCH_BYTES as usize];
    fs::write(&image, &bytes).expect("recorded setup image");
    cache.publish(&snapshot_key, &image).expect("publish setup image");
    cache.record_setup(&snapshot_key).expect("record setup key");
    match change {
        RestoreChangeKind::None => {}
        RestoreChangeKind::Evict => {
            *fixture.change_before_restore.lock().expect("cache change") =
                Some(RestoreCacheChange::Evict(Arc::clone(&cache), snapshot_key.clone()));
        }
        RestoreChangeKind::Corrupt => {
            let mut corrupt = bytes.clone();
            corrupt[SETUP_MARKER_OFFSET] ^= SETUP_MARKER_BYTE;
            *fixture.change_before_restore.lock().expect("cache change") =
                Some(RestoreCacheChange::Corrupt(
                    fixture
                        ._root
                        .path()
                        .join("agent-environment-cache")
                        .join(format!("{snapshot_key}.img")),
                    corrupt,
                ));
        }
        RestoreChangeKind::LateCorrupt => {
            let mut corrupt = bytes.clone();
            corrupt[SETUP_MARKER_OFFSET] ^= SETUP_MARKER_BYTE;
            *fixture.change_after_restore.lock().expect("late change") = Some((
                fixture
                    ._root
                    .path()
                    .join("agent-environment-cache")
                    .join(format!("{snapshot_key}.img")),
                corrupt,
            ));
        }
        RestoreChangeKind::Republish => {
            let mut replacement = bytes.clone();
            replacement[SETUP_MARKER_OFFSET] ^= SETUP_MARKER_BYTE;
            *fixture.change_before_restore.lock().expect("cache change") =
                Some(RestoreCacheChange::Republish(
                    Arc::clone(&cache),
                    snapshot_key.clone(),
                    image,
                    replacement,
                ));
        }
    }
    let context = RunContext {
        run_id: fixture.spec.description().run_id,
        attempt: RunAttempt::new(1),
        account_lease: None,
        egress_account_id: None,
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("text"),
            Vec::new(),
        )
        .expect("input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: contained_guest_launch(),
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: None,
        environment: Some(AgentEnvironmentRun {
            snapshot_key: "d".repeat(64),
            setup: vec![AgentEnvironmentCommand {
                executable: "true".to_owned(),
                args: Vec::new(),
            }],
            setup_network: Vec::new(),
            agent_network: Vec::new(),
            toolchain_layers: Vec::new(),
            cli_layers: Vec::new(),
            prepared_key: Some(agents::PreparedEnvironmentKey {
                architecture,
                base_image_digest: sha2::Sha256::digest(BASE_BYTES).into(),
                mounted_layers: Vec::new(),
            }),
            cache: Arc::clone(&cache),
            staged_inputs: Some(
                tempfile::Builder::new().prefix(".gitvane-setup-").tempdir().expect("stage"),
            ),
        }),
        restored_environment_key: cache.select_setup_snapshot(&snapshot_key).expect("selection"),
    };
    let artifacts = if change == RestoreChangeKind::LateCorrupt {
        fs::write(fixture._root.path().join("kernel"), WORKER_KERNEL_BYTES).expect("plan kernel");
        SessionArtifacts::new(
            SessionArtifactFiles {
                manifest: fixture._root.path().join("manifest"),
                manifest_bytes: WORKER_MANIFEST_BYTES.len() as u64,
                kernel: fixture._root.path().join("kernel"),
                kernel_sha256: sha2::Sha256::digest(WORKER_KERNEL_BYTES).into(),
                kernel_bytes: WORKER_KERNEL_BYTES.len() as u64,
                base_disk: fixture.base_path.clone(),
                base_disk_sha256: sha2::Sha256::digest(BASE_BYTES).into(),
                base_disk_bytes: BASE_BYTES.len() as u64,
            },
            None,
            fixture._root.path().join("runtime"),
        )
        .expect("plan artifacts")
    } else {
        fixture.artifacts.clone()
    };
    let runner = MicroVmRunner::new(
        architecture,
        MANIFEST_DIGEST.to_owned(),
        artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    let handle = runner.start(context).await.expect("setup launch");
    let sent = requests.lock().expect("requests").clone();
    let scratch_path = {
        let records = fixture.records.lock().expect("records");
        assert_eq!(records.len(), 1);
        records[0].scratch_path.clone()
    };
    let attached = fs::read(scratch_path).expect("attached scratch");
    if change != RestoreChangeKind::None {
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0][GUEST_REQUEST_WORKSPACE_INDEX], GUEST_REQUEST_SETUP_MODE);
        assert_eq!(sent[1][GUEST_REQUEST_WORKSPACE_INDEX], GUEST_REQUEST_AGENT_OVERLAY_MODE);
        assert_eq!(attached, blank);
        assert!(cache.contains(&snapshot_key).expect("published cold setup"));
        assert!(cache.setup_recorded(&snapshot_key).expect("recorded cold setup"));
        assert_eq!(cache.last_setup_skipped(&snapshot_key).expect("setup decision"), Some(false));
    } else {
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0][GUEST_REQUEST_WORKSPACE_INDEX], GUEST_REQUEST_AGENT_OVERLAY_MODE);
        assert_eq!(attached, bytes);
        assert_ne!(attached, blank);
        assert_eq!(cache.last_setup_skipped(&snapshot_key).expect("setup decision"), Some(true));
    }
    runner.stop(&handle).await.expect("stop");
}

#[tokio::test]
async fn restored_setup_image_skips_setup_and_launches_agent() {
    launch_with_published_setup_image(RestoreChangeKind::None).await;
}

#[tokio::test]
async fn evicted_setup_image_before_scratch_copy_runs_setup_cold() {
    launch_with_published_setup_image(RestoreChangeKind::Evict).await;
}

#[tokio::test]
async fn changed_setup_image_before_scratch_copy_runs_setup_cold() {
    launch_with_published_setup_image(RestoreChangeKind::Corrupt).await;
}

#[tokio::test]
async fn changed_setup_image_after_scratch_copy_runs_setup_cold() {
    launch_with_published_setup_image(RestoreChangeKind::LateCorrupt).await;
}

#[tokio::test]
async fn republished_setup_image_before_scratch_copy_runs_setup_cold() {
    launch_with_published_setup_image(RestoreChangeKind::Republish).await;
}

async fn setup_start_refusal(reply: Vec<u8>, stop_fails: bool) -> Error {
    setup_start_refusal_with_budget(reply, stop_fails, store::AGENT_ENVIRONMENT_CACHE_BUDGET_BYTES)
        .await
}

async fn setup_start_refusal_with_budget(
    reply: Vec<u8>,
    stop_fails: bool,
    cache_budget: u64,
) -> Error {
    let fixture = Fixture::new(None);
    fixture.stop_fails.store(stop_fails, Ordering::Release);
    *fixture.doorbell_reply.lock().expect("reply") = reply;
    let (_lease, worktree_handle) = contained_service(&fixture);
    let cache = Arc::new(
        AgentEnvironmentCache::with_budget(fixture._root.path(), cache_budget).expect("cache"),
    );
    let snapshot_key = "b".repeat(64);
    let context = RunContext {
        run_id: fixture.spec.description().run_id,
        attempt: RunAttempt::new(1),
        account_lease: None,
        egress_account_id: None,
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("text"),
            Vec::new(),
        )
        .expect("input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: contained_guest_launch(),
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: None,
        environment: Some(AgentEnvironmentRun {
            snapshot_key: snapshot_key.clone(),
            setup: vec![AgentEnvironmentCommand {
                executable: "true".to_owned(),
                args: Vec::new(),
            }],
            setup_network: Vec::new(),
            agent_network: Vec::new(),
            toolchain_layers: Vec::new(),
            cli_layers: Vec::new(),
            prepared_key: None,
            cache: Arc::clone(&cache),
            staged_inputs: Some(
                tempfile::Builder::new().prefix(".gitvane-setup-").tempdir().expect("stage"),
            ),
        }),
        restored_environment_key: None,
    };
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner");
    let Err(failure) = runner.start(context).await else {
        panic!("setup must refuse agent start");
    };
    assert!(!cache.setup_recorded(&snapshot_key).expect("setup key"));
    failure
}

#[tokio::test]
async fn setup_image_over_cache_budget_refuses_before_launch() {
    let error =
        setup_start_refusal_with_budget(guest_frame(GUEST_ACK), false, SCRATCH_BYTES - 1).await;
    assert!(matches!(
        error,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::ScratchCacheLimit { requested_bytes, cache_bytes },
        } if requested_bytes == SCRATCH_BYTES && cache_bytes == SCRATCH_BYTES - 1
    ));
}

#[tokio::test]
async fn setup_exit_failure_refuses_agent_start_with_typed_cause() {
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&guest_frame(&[GUEST_EXIT_KIND, 0, 0, 0, SETUP_FAILURE_CODE, 0]));
    assert!(matches!(
        setup_start_refusal(reply, false).await,
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupFailed }
    ));
}

#[tokio::test]
async fn setup_guest_protocol_failure_keeps_isolation_refusal() {
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&GUEST_INVALID_LENGTH_FRAME);
    assert!(matches!(
        setup_start_refusal(reply, false).await,
        Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::FrameLength {
                observed: 0,
                ..
            })
        }
    ));
}

#[tokio::test]
async fn setup_guest_timeout_keeps_typed_setup_cause() {
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&guest_frame(GUEST_TIMEOUT_FRAME));
    assert!(matches!(
        setup_start_refusal(reply, false).await,
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupTimedOut }
    ));
}

#[tokio::test]
async fn setup_timeout_with_backend_stop_failure_keeps_primary_and_cleanup() {
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&guest_frame(GUEST_TIMEOUT_FRAME));
    let error = setup_start_refusal(reply, true).await;
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupTimedOut }
    ));
    assert!(error.cleanup().is_some());
    assert_eq!(error.code(), "agent_environment_setup_timed_out");
}

#[tokio::test]
async fn setup_exit_with_backend_stop_failure_keeps_primary_and_cleanup() {
    let mut reply = guest_frame(GUEST_ACK);
    reply.extend_from_slice(&guest_frame(&[GUEST_EXIT_KIND, 0, 0, 0, SETUP_FAILURE_CODE, 0]));
    let error = setup_start_refusal(reply, true).await;
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupFailed }
    ));
    assert!(error.cleanup().is_some());
    assert_eq!(error.code(), "agent_environment_setup_failed");
}

#[tokio::test]
async fn micro_vm_runner_admits_guest_server_before_returning_handle() {
    let fixture = Fixture::new(None);
    let definition = McpServerDefinition {
        id: GUEST_MCP_SERVER_ID.to_owned(),
        transport: McpServerTransport::GuestStreamableHttp,
        executable: GUEST_MCP_HTTP_URL.to_owned(),
        args: Vec::new(),
        env_refs: Vec::new(),
        workdir: None,
    };
    let effective = guest_mcp_effective(definition.clone());
    let configuration_digest =
        effective_configuration_digest(&effective).expect("effective digest");
    let activation: McpServerActivation = serde_json::from_value(serde_json::json!({
        "repositoryIdentity": fixture.worktree.repository_id.clone(),
        "serverId": GUEST_MCP_SERVER_ID,
        "definitionDigest": definition.definition_digest(&fixture.worktree.canonical_path).expect("definition digest"),
        "active": true,
        "updatedAtMs": GUEST_MCP_ACTIVATION_TIME,
    })).expect("activation");
    let run_id = fixture.spec.description().run_id;
    let grant = RunToolGrant::new(
        run_id,
        FENCE,
        configuration_digest,
        vec![GitVaneTool::RepositoryStatus],
        GUEST_MCP_EXPIRATION,
    )
    .expect("grant");
    let (_lease, worktree_handle) = contained_service(&fixture);
    let frames = Arc::clone(&fixture.profile_frames);
    let requests = Arc::clone(&fixture.doorbell_requests);
    let early_exit = Arc::clone(&fixture.early_exit);
    let exit_notify = Arc::clone(&fixture.exit_notify);
    let cli_layer_path = fixture._root.path().join("codex-layer");
    fs::write(&cli_layer_path, ON_DEMAND_CLI_LAYER_BYTES).expect("codex layer");
    let cli_layer = GuestLayerDisk::new(
        CONTAINED_GUEST_PROGRAM.to_owned(),
        cli_layer_path,
        sha2::Sha256::digest(ON_DEMAND_CLI_LAYER_BYTES).into(),
        ON_DEMAND_CLI_LAYER_BYTES.len() as u64,
    );
    let cli_layer_loads = Arc::new(AtomicUsize::new(0));
    let load_count = Arc::clone(&cli_layer_loads);
    let context = RunContext {
        account_lease: None,
        egress_account_id: None,
        run_id,
        attempt: RunAttempt::new(1),
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("bounded task input"),
            Vec::new(),
        )
        .expect("task input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: GuestLaunchProfile {
                arguments: vec![CODEX_GUEST_OVERRIDE.to_owned()],
                ..contained_guest_launch()
            },
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: Some(GuestMcpAdmission { effective, activations: vec![activation], grant }),
        environment: None,
        restored_environment_key: None,
    };
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner")
    .with_layer_loader(Arc::new(move |selector| {
        assert_eq!(selector, CONTAINED_GUEST_PROGRAM);
        load_count.fetch_add(1, Ordering::SeqCst);
        let layer = cli_layer.clone();
        Box::pin(async move { Ok(layer) })
    }));
    let expected_stdin = serde_json::to_vec(&context.input).expect("complete run input");
    let handle = runner.start(context).await.expect("run start");
    assert_eq!(cli_layer_loads.load(Ordering::SeqCst), 1);
    {
        let sent = requests.lock().expect("requests");
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0][GUEST_REQUEST_COMMAND_INDEX],
            agents::microvm::task_protocol::supported_executable(Path::new("/bin/codex"))
                .expect("guest command")
        );
        assert!(sent[0].windows(b"--json".len()).any(|part| part == b"--json"));
        let mut override_before_stdin = u16::try_from(CODEX_GUEST_OVERRIDE.len())
            .expect("override length")
            .to_be_bytes()
            .to_vec();
        override_before_stdin.extend_from_slice(CODEX_GUEST_OVERRIDE.as_bytes());
        override_before_stdin.extend_from_slice(
            &u16::try_from("-".len()).expect("stdin marker length").to_be_bytes(),
        );
        override_before_stdin.push(b'-');
        assert!(
            sent[0]
                .windows(override_before_stdin.len())
                .any(|part| part == override_before_stdin.as_slice())
        );
        assert!(
            sent[0].windows(CONTAINED_MODEL.len()).any(|part| part == CONTAINED_MODEL.as_bytes())
        );
        assert!(
            sent[0].windows(CONTAINED_TASK.len()).any(|part| part == CONTAINED_TASK.as_bytes())
        );
        let request_prefix =
            sent[0].strip_suffix(expected_stdin.as_slice()).expect("complete run input at end");
        assert!(
            !request_prefix
                .windows(b"\"instructions\"".len())
                .any(|part| part == b"\"instructions\"")
        );
    }
    let _output = handle.take_output().await.expect("run output receiver");
    assert!(frames.lock().expect("frames").iter().any(|frame| frame.starts_with(b"mcp-install:")));
    early_exit.store(true, Ordering::Release);
    exit_notify.notify_one();
    tokio::time::timeout(GUEST_MCP_TEST_DEADLINE, async {
        loop {
            if frames.lock().expect("frames").iter().any(|frame| frame == b"mcp-revoke:server") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("monitor teardown");
    runner.stop(&handle).await.expect("run stop after teardown");
    assert_eq!(
        frames
            .lock()
            .expect("frames")
            .iter()
            .filter(|frame| frame.as_slice() == b"mcp-revoke:server")
            .count(),
        1
    );
}

#[tokio::test]
async fn non_subscription_run_without_fetchable_cli_layer_refuses_at_launch() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let (_lease, worktree_handle) = contained_service(&fixture);
    let requests = Arc::clone(&fixture.doorbell_requests);
    let context = RunContext {
        account_lease: None,
        egress_account_id: None,
        run_id,
        attempt: RunAttempt::new(1),
        worktree: fixture.worktree.clone(),
        required_isolation: IsolationClass::MicroVm,
        lease_fence: RepositoryLeaseFence::new(FENCE).expect("fence"),
        launch_fence: Arc::new(AllowRunStartFence),
        repository_path: fixture
            ._root
            .path()
            .join("checkout")
            .to_str()
            .expect("checkout")
            .to_owned(),
        worktree_handle,
        owner: CONTAINED_OWNER.to_owned(),
        task: CONTAINED_TASK.to_owned(),
        input: AgentRunInput::new(
            BoundedText::new(CONTAINED_TASK.to_owned()).expect("bounded task input"),
            Vec::new(),
        )
        .expect("task input")
        .with_provider_model(contained_model()),
        timing: contained_timing(),
        launch: RunLaunch::Guest(GuestRunLaunch {
            profile: contained_guest_launch(),
            environment: Vec::new(),
            limits: WorkerProcessLimits {
                max_runtime: CONTAINED_RUNTIME,
                termination_grace: CONTAINED_WAIT,
                drain_deadline: CONTAINED_WAIT,
                output_updates: CONTAINED_OUTPUT_CAPACITY,
            },
        }),
        lane_launch: None,
        guest_mcp: None,
        environment: None,
        restored_environment_key: None,
    };
    let runner = MicroVmRunner::new(
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
        fixture.artifacts,
        fixture.scratch_root,
        fixture.limits,
        REVISION,
        fixture.services,
    )
    .expect("runner")
    .with_layer_loader(Arc::new(|_| {
        Box::pin(async {
            Err::<GuestLayerDisk, Error>(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::GuestLayerUnavailable,
            })
        })
    }));
    let Err(failure) = runner.start(context).await else {
        panic!("missing CLI layer must refuse launch");
    };
    assert!(matches!(
        failure,
        Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        }
    ));
    assert!(requests.lock().expect("requests").is_empty());
}

#[tokio::test]
async fn opening_repository_and_starting_session_launches_no_guest_mcp_server() {
    let fixture = Fixture::new(None);
    let checkout = fixture._root.path().join("checkout");
    let opened = git_engine::discover_repository_root(&checkout, false).expect("repository open");
    assert_eq!(opened, checkout);
    let frames = Arc::clone(&fixture.profile_frames);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    assert!(frames.lock().expect("frames").is_empty());
    session.stop(STOP_GRACE).await.expect("stop");
    assert!(frames.lock().expect("frames").is_empty());
}

#[tokio::test]
async fn guest_mcp_install_protocol_carries_admitted_destination_and_tools() {
    let fixture = Fixture::new(None);
    let definition = McpServerDefinition {
        id: GUEST_MCP_SERVER_ID.to_owned(),
        transport: McpServerTransport::GuestStreamableHttp,
        executable: GUEST_MCP_HTTP_URL.to_owned(),
        args: Vec::new(),
        env_refs: Vec::new(),
        workdir: None,
    };
    let effective = guest_mcp_effective(definition.clone());
    let frames = Arc::clone(&fixture.profile_frames);
    let (session, run, activation, grant, _root) =
        guest_mcp_session(fixture, &definition, &effective).await;
    let config = prepare_guest_servers(&run, &effective, &[activation], &grant).expect("admit");
    assert_eq!(config.servers().len(), 1);
    {
        let sent = frames.lock().expect("frames");
        let install = sent
            .iter()
            .find_map(|frame| frame.strip_prefix(b"mcp-install:"))
            .expect("install request");
        let payload: serde_json::Value = serde_json::from_slice(install).expect("install JSON");
        assert_eq!(payload["httpDestination"].as_str(), Some(GUEST_MCP_HTTP_URL));
        assert_eq!(payload["approvedTools"], serde_json::json!([GUEST_MCP_TOOL_NAME]));
    }
    session.stop(STOP_GRACE).await.expect("stop");
    assert!(frames.lock().expect("frames").iter().any(|frame| frame == b"mcp-revoke:server"));
}

#[tokio::test]
async fn guest_mcp_file_protocol_sends_immutable_content_and_digest() {
    let fixture = Fixture::new(None);
    let file = fixture.worktree.canonical_path.join(GUEST_MCP_FILE_PATH);
    fs::create_dir(file.parent().expect("tools directory")).expect("tools directory");
    fs::write(&file, GUEST_MCP_FILE_BYTES).expect("executable");
    fs::set_permissions(&file, fs::Permissions::from_mode(GUEST_MCP_FILE_MODE))
        .expect("executable mode");
    let definition = McpServerDefinition {
        id: GUEST_MCP_SERVER_ID.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: GUEST_MCP_FILE_PATH.to_owned(),
        args: Vec::new(),
        env_refs: Vec::new(),
        workdir: None,
    };
    let effective = guest_mcp_effective(definition.clone());
    let frames = Arc::clone(&fixture.profile_frames);
    let (session, run, activation, grant, _root) =
        guest_mcp_session(fixture, &definition, &effective).await;
    prepare_guest_servers(&run, &effective, &[activation], &grant).expect("admit");
    {
        let sent = frames.lock().expect("frames");
        let file_frame =
            sent.iter().find_map(|frame| frame.strip_prefix(b"mcp-file:")).expect("file transfer");
        let payload: serde_json::Value = serde_json::from_slice(file_frame).expect("file JSON");
        let digest = format!("{:x}", sha2::Sha256::digest(GUEST_MCP_FILE_BYTES));
        assert_eq!(payload["repositoryFileSha256"].as_str(), Some(digest.as_str()));
        let encoded = payload["bytesBase64"].as_str().expect("file bytes");
        use base64::Engine;
        let transferred =
            base64::engine::general_purpose::STANDARD.decode(encoded).expect("base64");
        assert_eq!(transferred.as_slice(), GUEST_MCP_FILE_BYTES);
        let install = sent
            .iter()
            .find_map(|frame| frame.strip_prefix(b"mcp-install:"))
            .expect("install request");
        let command: serde_json::Value = serde_json::from_slice(install).expect("install JSON");
        assert_eq!(command["verifyRepositoryFileBeforeExec"], true);
        assert_eq!(
            command["repositoryFileBytesLen"].as_u64(),
            Some(GUEST_MCP_FILE_BYTES.len() as u64)
        );
    }
    session.stop(STOP_GRACE).await.expect("stop");
}

fn guest_mcp_effective(definition: McpServerDefinition) -> EffectiveConfiguration {
    EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy {
            default_decision: McpDecision::Deny,
            entries: vec![McpPolicyEntry {
                server: definition.id.clone(),
                tool: GUEST_MCP_TOOL_NAME.to_owned(),
                decision: McpDecision::Allow,
            }],
        },
        mcp_servers: vec![definition],
    }
}

async fn guest_mcp_session(
    fixture: Fixture,
    definition: &McpServerDefinition,
    effective: &EffectiveConfiguration,
) -> (Arc<MicroVmSession>, GuestMcpRun, McpServerActivation, RunToolGrant, TempDir) {
    let root = fixture.worktree.canonical_path.clone();
    let repository_identity = fixture.worktree.repository_id.clone();
    let run_id = fixture.spec.description().run_id;
    let digest = effective_configuration_digest(effective).expect("effective digest");
    let definition_digest = definition.definition_digest(&root).expect("definition digest");
    let activation = serde_json::from_value(serde_json::json!({
        "repositoryIdentity": repository_identity.clone(),
        "serverId": definition.id.as_str(),
        "definitionDigest": definition_digest,
        "active": true,
        "updatedAtMs": GUEST_MCP_ACTIVATION_TIME,
    }))
    .expect("activation");
    let grant = RunToolGrant::new(
        run_id,
        FENCE,
        digest.clone(),
        vec![GitVaneTool::RepositoryStatus],
        GUEST_MCP_EXPIRATION,
    )
    .expect("grant");
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let session = Arc::new(session);
    let vm: Arc<dyn GuestMcpVm> = session.clone();
    let run = GuestMcpRun::new(
        run_id,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        repository_identity,
        digest,
        root,
        vm,
    )
    .expect("guest run");
    (session, run, activation, grant, fixture._root)
}

#[tokio::test]
async fn stopping_session_revokes_registered_guest_server() {
    let fixture = Fixture::new(None);
    let frames = Arc::clone(&fixture.profile_frames);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    session.mark_guest_mcp_server(GUEST_MCP_SERVER_ID).expect("register server");
    session.stop(STOP_GRACE).await.expect("stop");
    assert!(frames.lock().expect("frames").iter().any(|payload| payload == b"mcp-revoke:server"));
}

#[tokio::test]
async fn dropping_session_revokes_registered_guest_server() {
    let fixture = Fixture::new(None);
    let frames = Arc::clone(&fixture.profile_frames);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    session.mark_guest_mcp_server(GUEST_MCP_SERVER_ID).expect("register server");
    drop(session);
    tokio::time::timeout(GUEST_MCP_TEST_DEADLINE, async {
        loop {
            if frames.lock().expect("frames").iter().any(|payload| payload == b"mcp-revoke:server")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("guest revocation");
}

#[tokio::test]
async fn live_guest_receives_body_free_inbox_doorbell_with_run_fence() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let requests = Arc::clone(&fixture.doorbell_requests);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let fence = RepositoryLeaseFence::new(FENCE).expect("fence");
    session.send_inbox_doorbell(run_id, fence, REVISION).await.expect("doorbell");
    let recorded = requests.lock().expect("requests").clone();
    assert_eq!(recorded.len(), 1);
    let request = &recorded[0];
    assert_eq!(
        request,
        &agents::microvm::task_protocol::encode_inbox_doorbell(REVISION).expect("wire request")
    );
    assert!(!request.windows(CONTAINED_TASK.len()).any(|bytes| bytes == CONTAINED_TASK.as_bytes()));
    let refused = [
        session.send_inbox_doorbell(AgentRunId::from_bytes([0; 16]), fence, REVISION).await,
        session
            .send_inbox_doorbell(
                run_id,
                RepositoryLeaseFence::new(FENCE + 1).expect("other fence"),
                REVISION,
            )
            .await,
    ];
    assert_eq!(refused.len(), 2);
    assert!(refused.iter().all(|result| matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. })
    )));
    assert_eq!(requests.lock().expect("requests").len(), recorded.len());
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn live_guest_nonzero_doorbell_exit_is_delivery_refusal() {
    const DOORBELL_FAILURE_EXIT_CODE: u8 = 1;
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let mut reply = DOORBELL_REPLY.to_vec();
    let code_index = reply.len().checked_sub(2).expect("exit frame");
    reply[code_index] = DOORBELL_FAILURE_EXIT_CODE;
    *fixture.doorbell_reply.lock().expect("guest reply") = reply;
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let fence = RepositoryLeaseFence::new(FENCE).expect("fence");
    assert!(matches!(
        session.send_inbox_doorbell(run_id, fence, REVISION).await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InboxDoorbellDeliveryFailed { exit_code },
        }) if exit_code == i32::from(DOORBELL_FAILURE_EXIT_CODE)
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn raw_guest_mcp_install_is_refused_before_transport() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let worktree_path = fixture.worktree.canonical_path.clone();
    let frames = Arc::clone(&fixture.profile_frames);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    session
        .exchange_guest_mcp_command(
            run_id,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            &worktree_path,
            b"mcp-revoke:server",
            b"mcp-revoked:server",
        )
        .expect("admitted control exchange");
    let prior_frames = frames.lock().expect("frames").len();
    assert!(prior_frames > 0);
    let result = session.exchange_guest_mcp_command(
        run_id,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        &worktree_path,
        b"mcp-install:{}",
        b"mcp-installed:server",
    );
    assert!(matches!(
        result,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected })
    ));
    assert_eq!(frames.lock().expect("frames").len(), prior_frames);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn guest_mcp_exchange_times_out_and_closes_session() {
    let fixture = Fixture::new(Some(Failure::SlowGuestMcp));
    let run_id = fixture.spec.description().run_id;
    let worktree_path = fixture.worktree.canonical_path.clone();
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let started = Instant::now();
    let result = session.exchange_guest_mcp_command(
        run_id,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        &worktree_path,
        b"mcp-revoke:server",
        b"mcp-revoked:server",
    );
    assert!(matches!(result, Err(Error::AgentTooling { reason: AgentToolingRejection::TimedOut })));
    assert!(started.elapsed() < GUEST_MCP_TEST_DEADLINE);
    assert!(!fixture.exchange_active.load(Ordering::Acquire));
    assert!(
        session
            .exchange_guest_mcp_command(
                run_id,
                RepositoryLeaseFence::new(FENCE).expect("fence"),
                &worktree_path,
                b"mcp-revoke:server",
                b"mcp-revoked:server",
            )
            .is_err()
    );
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_mcp_open_sends_relay_hello_to_guest() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let mcp_hellos = Arc::clone(&fixture.mcp_hellos);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let channel = session
        .open_host_mcp_channel(
            run_id,
            RepositoryLeaseFence::new(FENCE).expect("fence"),
            agents::microvm::backend::RELAY_PORT,
        )
        .await
        .expect("mcp channel");
    {
        let hello = mcp_hellos.lock().expect("mcp hellos");
        assert_eq!(hello.len(), 1);
        let actual: serde_json::Value = serde_json::from_slice(&hello[0]).expect("relay hello");
        assert_eq!(
            actual,
            serde_json::json!({
                "runId": run_id,
                "fence": FENCE,
                "vmId": channel.peer_session_id(),
                "nonce": channel.peer_nonce(),
            })
        );
    }
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_mcp_write_completes_while_guest_read_is_pending() {
    let fixture = Fixture::new(Some(Failure::BlockingMcp));
    let log = Arc::clone(&fixture.log);
    let run_id = fixture.spec.description().run_id;
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let channel = Arc::new(
        session
            .open_host_mcp_channel(
                run_id,
                RepositoryLeaseFence::new(FENCE).expect("fence"),
                agents::microvm::backend::RELAY_PORT,
            )
            .await
            .expect("mcp channel"),
    );
    let reader = Arc::clone(&channel);
    let read = tokio::spawn(async move { reader.read(BLOCKING_MCP_READ_BYTES).await });
    tokio::time::timeout(BLOCKING_MCP_WRITE_TIMEOUT, async {
        loop {
            if log.lock().expect("log").contains(&"mcp_read_pending") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("read pending");
    tokio::time::timeout(BLOCKING_MCP_WRITE_TIMEOUT, channel.write(BLOCKING_MCP_REQUEST))
        .await
        .expect("write while reading")
        .expect("write");
    assert_eq!(
        tokio::time::timeout(BLOCKING_MCP_WRITE_TIMEOUT, read)
            .await
            .expect("read completed")
            .expect("read task")
            .expect("read"),
        BLOCKING_MCP_RESPONSE
    );
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn micro_vm_inspection_probes_exit_before_monitor_changes_cached_status() {
    let fixture = Fixture::new(None);
    let probe_lost = Arc::clone(&fixture.probe_lost);
    let (session, events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let handle = session
        .into_run_handle(events, RunAttempt::new(STOP_SCAN_RUN_ATTEMPT))
        .expect("run handle");
    assert_eq!(handle.inspect_micro_vm().await.expect("live probe"), RunnerLiveness::Alive);
    probe_lost.store(true, Ordering::Release);
    assert_eq!(handle.cached_liveness_for_test(), RunnerLiveness::Alive);
    assert_eq!(handle.inspect_micro_vm().await.expect("exit probe"), RunnerLiveness::Unknown);
    assert_eq!(handle.cached_liveness_for_test(), RunnerLiveness::Alive);
    handle.stop_micro_vm().await.expect("stop");
}

#[tokio::test]
async fn micro_vm_inspection_probes_exit_while_monitor_is_deferred() {
    let fixture = Fixture::new(None);
    let early_exit = Arc::clone(&fixture.early_exit);
    let defer_exit_monitor = Arc::clone(&fixture.defer_exit_monitor);
    let exit_notify = Arc::clone(&fixture.exit_notify);
    defer_exit_monitor.store(true, Ordering::Release);
    let (session, events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let handle = session
        .into_run_handle(events, RunAttempt::new(STOP_SCAN_RUN_ATTEMPT))
        .expect("run handle");
    assert_eq!(handle.inspect_micro_vm().await.expect("live probe"), RunnerLiveness::Alive);
    early_exit.store(true, Ordering::Release);
    assert_eq!(handle.cached_liveness_for_test(), RunnerLiveness::Alive);
    assert_eq!(handle.inspect_micro_vm().await.expect("exit probe"), RunnerLiveness::Unknown);
    assert_eq!(handle.cached_liveness_for_test(), RunnerLiveness::Alive);
    defer_exit_monitor.store(false, Ordering::Release);
    exit_notify.notify_one();
    tokio::time::timeout(INSPECTION_MONITOR_EXIT_DEADLINE, async {
        loop {
            if handle.cached_liveness_for_test()
                == RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Failed {
                    stage: MicroVmStage::Stream,
                }))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("monitor exit deadline");
    handle.stop_micro_vm().await.expect("stop");
}

#[tokio::test]
async fn run_handle_exposes_bounded_session_events_once() {
    let fixture = Fixture::new_with_stream(None, 1);
    let (session, events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    session
        .record_egress_denial(
            EgressHost::try_from("denied.example".to_owned()).expect("host"),
            EgressDenyReason::HostNotAllowed,
        )
        .expect("denial");
    let handle = session.into_run_handle(events, RunAttempt::new(1)).expect("run handle");
    let mut events = handle.take_micro_vm_events().expect("event receiver");
    assert!(handle.take_micro_vm_events().is_err());
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("first deadline")
        .expect("first event");
    let second = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("second deadline")
        .expect("second event");
    let observed = [first, second];
    assert_eq!(observed.len(), 2);
    assert_eq!(
        observed.iter().filter(|event| matches!(event, SessionEvent::Stdout { .. })).count(),
        1
    );
    assert_eq!(
        observed.iter().filter(|event| matches!(event, SessionEvent::EgressDenied { .. })).count(),
        1
    );
    handle.stop_micro_vm().await.expect("stop");
    let terminal = events.recv().await.expect("exit");
    assert!(matches!(terminal, SessionEvent::Exited { .. }));
}

#[tokio::test]
async fn fake_vsock_egress_request_emits_denial_on_run_stream() {
    let fixture =
        Fixture::new_with_output_frames(None, 0, OUTPUT_BYTES, vec![GuestChannel::Egress]);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("deadline")
        .expect("event");
    assert!(matches!(
        event,
        SessionEvent::EgressDenied { reason: EgressDenyReason::InvalidRequest, .. }
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

fn scan_release_gate() -> (std::sync::mpsc::Sender<()>, Arc<Mutex<std::sync::mpsc::Receiver<()>>>) {
    let (release, gate) = std::sync::mpsc::channel();
    (release, Arc::new(Mutex::new(gate)))
}

fn await_scan_release(gate: &Mutex<std::sync::mpsc::Receiver<()>>) {
    let waiting = gate.lock().expect("scan gate");
    assert!(waiting.recv().is_err(), "scan gate carries no message");
}

#[tokio::test]
async fn slow_worktree_scan_drains_guest_frames_and_answers_egress() {
    let fixture = Fixture::new(None);
    let scan_started = Arc::new(Notify::new());
    let (scan_release, scan_gate) = scan_release_gate();
    let started = Arc::clone(&scan_started);
    let gate = Arc::clone(&scan_gate);
    let services = fixture.services.with_worktree_revalidator_for_test(Arc::new(move |share| {
        started.notify_one();
        await_scan_release(&gate);
        share.revalidate()
    }));
    let frames = Arc::clone(&fixture.frames);
    let frames_available = Arc::clone(&fixture.frames_available);
    let egress_replies = Arc::clone(&fixture.egress_replies);
    let guest_nonce = Arc::clone(&fixture.guest_nonce);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, scan_started.notified())
        .await
        .expect("scan started");
    tokio::time::sleep(SLOW_SCAN_OVERDUE).await;
    let nonce = guest_nonce.lock().expect("guest nonce").expect("handshake nonce");
    let session_id = session.description().session_id.clone();
    let output = GuestFrame::new(
        GuestChannel::Stdio(StdioChannel::Stdout),
        session_id.clone(),
        nonce,
        FIRST_EVENT_SEQUENCE,
        SCAN_OUTPUT.to_vec(),
        agents::microvm::protocol::FrameLimits::default(),
    )
    .expect("output frame");
    let egress = GuestFrame::new(
        GuestChannel::Egress,
        session_id,
        nonce,
        FIRST_EVENT_SEQUENCE,
        egress_json_with_credit(INVALID_SCAN_EGRESS_REQUEST.to_vec(), SCAN_EGRESS_CREDIT),
        agents::microvm::protocol::FrameLimits::default(),
    )
    .expect("egress frame");
    frames.lock().expect("frames").extend([output, egress]);
    frames_available.notify_one();
    let mut delivered = Vec::new();
    for _ in 0..EXPECTED_SCAN_GUEST_EVENTS {
        delivered.push(
            tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, events.recv())
                .await
                .expect("event deadline")
                .expect("guest event"),
        );
    }
    let drained_frames =
        delivered.iter().filter(|event| matches!(event, SessionEvent::Stdout { .. })).count();
    assert!(drained_frames >= MIN_DRAINED_SCAN_FRAMES);
    assert_eq!(
        delivered.iter().filter(|event| matches!(event, SessionEvent::EgressDenied { .. })).count(),
        EXPECTED_SCAN_EGRESS_DENIALS
    );
    tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, async {
        loop {
            if !egress_replies.lock().expect("egress replies").is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("egress reply deadline");
    let reply_count = egress_replies.lock().expect("egress replies").len();
    assert!(reply_count > 0);
    assert_eq!(reply_count, EXPECTED_SCAN_EGRESS_REPLIES);
    drop(scan_release);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn stop_during_worktree_scan_confirms_teardown_and_ends_checks() {
    let fixture = Fixture::new(None);
    let scan_started = Arc::new(Notify::new());
    let (scan_release, scan_gate) = scan_release_gate();
    let checks = Arc::new(AtomicUsize::new(0));
    let scan_completed = Arc::new(AtomicBool::new(false));
    let started = Arc::clone(&scan_started);
    let gate = Arc::clone(&scan_gate);
    let checked = Arc::clone(&checks);
    let completed = Arc::clone(&scan_completed);
    let services = fixture.services.with_worktree_revalidator_for_test(Arc::new(move |share| {
        checked.fetch_add(1, Ordering::AcqRel);
        started.notify_one();
        await_scan_release(&gate);
        let result = share.revalidate();
        completed.store(true, Ordering::Release);
        result
    }));
    let (session, events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let handle = session
        .into_run_handle(events, RunAttempt::new(STOP_SCAN_RUN_ATTEMPT))
        .expect("run handle");
    tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, scan_started.notified())
        .await
        .expect("scan started");
    let stop_started = Instant::now();
    let stop = handle.stop_micro_vm();
    tokio::pin!(stop);
    assert!(tokio::time::timeout(SLOW_SCAN_OVERDUE, stop.as_mut()).await.is_err());
    drop(scan_release);
    let report = tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, stop.as_mut())
        .await
        .expect("stop deadline")
        .expect("stop report");
    assert!(stop_started.elapsed() < WORKTREE_MONITOR_TEST_DEADLINE);
    assert!(scan_completed.load(Ordering::Acquire));
    assert!(report.confirmed());
    assert!(!matches!(report.verdict(), RunnerStopVerdict::NotConfirmed));
    tokio::time::sleep(SLOW_SCAN_OVERDUE).await;
    let scan_count = checks.load(Ordering::Acquire);
    assert!(scan_count > 0);
    assert_eq!(scan_count, EXPECTED_STOP_SCAN_COUNT);

    let fixture = Fixture::new(None);
    let scan_started = Arc::new(Notify::new());
    let (scan_release, scan_gate) = scan_release_gate();
    let scan_completed = Arc::new(AtomicBool::new(false));
    let started = Arc::clone(&scan_started);
    let gate = Arc::clone(&scan_gate);
    let completed = Arc::clone(&scan_completed);
    let services = fixture.services.with_worktree_revalidator_for_test(Arc::new(move |share| {
        started.notify_one();
        await_scan_release(&gate);
        let result = share.revalidate();
        completed.store(true, Ordering::Release);
        result
    }));
    let (session, events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let handle = session
        .into_run_handle(events, RunAttempt::new(STOP_SCAN_RUN_ATTEMPT))
        .expect("run handle");
    tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, scan_started.notified())
        .await
        .expect("scan started");
    let stop = handle.stop_micro_vm();
    tokio::pin!(stop);
    assert!(tokio::time::timeout(WORKTREE_SCAN_STOP_OVERDUE, stop.as_mut()).await.is_err());
    assert!(!scan_completed.load(Ordering::Acquire));
    drop(scan_release);
    let report = tokio::time::timeout(WORKTREE_SCAN_STOP_TEST_DEADLINE, stop.as_mut())
        .await
        .expect("stop deadline")
        .expect("stop report");
    assert!(scan_completed.load(Ordering::Acquire));
    assert!(report.confirmed());
    assert!(!matches!(report.verdict(), RunnerStopVerdict::NotConfirmed));
    let repeated = tokio::time::timeout(SLOW_SCAN_OVERDUE, handle.stop_micro_vm())
        .await
        .expect("recorded teardown deadline")
        .expect("recorded teardown report");
    assert!(repeated.confirmed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worktree_revalidation_refusal_stops_session() {
    let fixture = Fixture::new_with_output_limit(None, 0, REVALIDATION_OUTPUT_BYTES);
    let checks = Arc::new(AtomicUsize::new(0));
    let scan_started = Arc::new(Notify::new());
    let (scan_release, scan_gate) = scan_release_gate();
    let checked = Arc::clone(&checks);
    let started = Arc::clone(&scan_started);
    let gate = Arc::clone(&scan_gate);
    let services = fixture.services.with_worktree_revalidator_for_test(Arc::new(move |_| {
        checked.fetch_add(1, Ordering::AcqRel);
        started.notify_one();
        await_scan_release(&gate);
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::ShareRevalidation,
            reason: MicroVmRefusal::UnsafeWorktree,
        })
    }));
    let log = Arc::clone(&fixture.log);
    let frames_available = Arc::clone(&fixture.frames_available);
    let ready_empty_frames = Arc::clone(&fixture.ready_empty_frames);
    let ready_sequence = Arc::clone(&fixture.ready_sequence);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, scan_started.notified())
        .await
        .expect("scan started");
    ready_empty_frames.store(true, Ordering::Release);
    frames_available.notify_one();
    let ready = tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, async {
        while ready_sequence.load(Ordering::Acquire) <= FIRST_EVENT_SEQUENCE {
            tokio::task::yield_now().await;
        }
    })
    .await;
    if ready.is_err() {
        ready_empty_frames.store(false, Ordering::Release);
    }
    ready.expect("ready transport");
    assert!(tokio::time::timeout(SLOW_SCAN_OVERDUE, events.recv()).await.is_err());
    drop(scan_release);
    let terminal = tokio::time::timeout(WORKTREE_MONITOR_TEST_DEADLINE, events.recv()).await;
    ready_empty_frames.store(false, Ordering::Release);
    let terminal = terminal.expect("terminal deadline").expect("terminal event");
    assert!(matches!(
        terminal,
        SessionEvent::Exited { outcome: GuestExit::HostRejected { cause }, .. }
            if cause.phase == MicroVmStage::ShareRevalidation
                && cause.source == HostFailureSource::Refused(MicroVmRefusal::UnsafeWorktree)
    ));
    assert!(ready_sequence.load(Ordering::Acquire) > FIRST_EVENT_SEQUENCE);
    assert!(checks.load(Ordering::Acquire) >= 1);
    session.stop(STOP_GRACE).await.expect("stop");
    assert!(log.lock().expect("log").contains(&FAILED_STATE_LOG));
}

#[tokio::test]
async fn guest_validation_refusal_and_following_request_reach_run_stream() {
    const EXPECTED_DECISIONS: usize = 2;
    let valid = serde_json::to_vec(&serde_json::json!({
        "capability": b"fake capability",
        "account_id": "101",
        "url": "https://allowed.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("valid request");
    let fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![
            egress_json_with_credit(b"{}".to_vec(), 1),
            egress_json_with_credit(valid, TEST_EGRESS_MAILBOX_CREDITS),
        ],
    );
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let mut decisions = Vec::new();
    for _ in 0..EXPECTED_DECISIONS {
        decisions.push(
            tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .expect("event deadline")
                .expect("decision"),
        );
    }
    assert_eq!(decisions.len(), EXPECTED_DECISIONS);
    assert_eq!(
        decisions
            .iter()
            .filter(|event| matches!(
                event,
                SessionEvent::EgressDenied { reason: EgressDenyReason::InvalidRequest, .. }
            ))
            .count(),
        1
    );
    assert_eq!(
        decisions
            .iter()
            .filter(|event| matches!(event, SessionEvent::EgressAllowed { .. }))
            .count(),
        1
    );
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn pending_egress_does_not_suspend_backend_exit_monitoring() {
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"pending capability",
        "account_id": "101",
        "url": "https://api.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    let fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    let started = Arc::new(Notify::new());
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::new(PendingGateway { started: Arc::clone(&started) }),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let early_exit = Arc::clone(&fixture.early_exit);
    let exit_notify = Arc::clone(&fixture.exit_notify);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    tokio::time::timeout(Duration::from_secs(2), started.notified()).await.expect("egress started");
    early_exit.store(true, Ordering::Release);
    exit_notify.notify_one();
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("exit deadline")
        .expect("exit event");
    assert!(matches!(
        event,
        SessionEvent::Exited { outcome: GuestExit::Failed { stage: MicroVmStage::Stream }, .. }
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn guest_refresh_failure_exits_with_typed_relogin_reason() {
    const UNAVAILABLE_STATUS: u16 = 503;
    const REQUEST_ID: u64 = 1;
    const REPLY_FRAMES: usize = 1;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"refresh capability",
        "account_id": "101",
        "url": REFRESH_REQUEST_URL,
        "method": "POST",
        "body": [],
    }))
    .expect("request");
    let fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::new(RefreshFailureGateway),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let decision = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("decision deadline")
        .expect("decision event");
    assert!(matches!(
        decision,
        SessionEvent::EgressDenied { reason: EgressDenyReason::TransportFailed, .. }
    ));
    let frames = wait_for_egress_frames(&replies, REQUEST_ID, REPLY_FRAMES).await;
    assert_eq!(frames.len(), REPLY_FRAMES);
    assert_eq!(&frames[0][..STATUS_BYTES], &UNAVAILABLE_STATUS.to_be_bytes());
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("exit deadline")
        .expect("exit event");
    assert!(matches!(
        event,
        SessionEvent::Exited { outcome: GuestExit::SubscriptionRefreshFailed, .. }
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn refresh_failure_keeps_typed_exit_when_decision_event_times_out() {
    const FILLER_REQUEST_IDS: [u64; 2] = [1, 2];
    const REFRESH_REQUEST_ID: u64 = 3;
    const REPLY_FRAMES: usize = 1;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    let fixture = Fixture::new(None);
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::new(SaturatedRefreshGateway {
            filler: FakeGateway {
                log: Arc::clone(&fixture.log),
                request_failure: false,
                expected_account: None,
            },
        }),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let direct_denials = SESSION_EVENT_QUEUE_CAPACITY
        - EMERGENCY_EVENT_RESERVATION
        - TERMINAL_EVENT_RESERVATION
        - TRUNCATION_EVENT_RESERVATION;
    assert!(direct_denials > 0);
    let host = EgressHost::try_from(TEST_EGRESS_HOST.to_owned()).expect("host");
    for _ in 0..direct_denials {
        session
            .record_egress_denial(host.clone(), EgressDenyReason::HostNotAllowed)
            .expect("fill event queue");
    }
    for request_id in FILLER_REQUEST_IDS {
        queue_egress_frame(
            &session,
            &nonce,
            &frames,
            &available,
            request_id,
            egress_request_with_credit(
                "https://allowed.example.test/",
                b"fake capability",
                TEST_EGRESS_MAILBOX_CREDITS,
            ),
        );
        let reply = wait_for_egress_frames(&replies, request_id, REPLY_FRAMES).await;
        assert_eq!(reply.len(), REPLY_FRAMES);
        assert_eq!(&reply[0][..STATUS_BYTES], &TEST_EGRESS_OK_STATUS.to_be_bytes());
    }
    let refresh = serde_json::to_vec(&serde_json::json!({
        "capability": b"fake capability",
        "account_id": "101",
        "url": REFRESH_REQUEST_URL,
        "method": "POST",
        "body": [],
    }))
    .expect("refresh request");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        REFRESH_REQUEST_ID,
        egress_json_with_credit(refresh, TEST_EGRESS_MAILBOX_CREDITS),
    );
    let reply = wait_for_egress_frames(&replies, REFRESH_REQUEST_ID, REPLY_FRAMES).await;
    assert_eq!(reply.len(), REPLY_FRAMES);
    assert_eq!(&reply[0][..STATUS_BYTES], &REAL_GATEWAY_UNAVAILABLE_STATUS.to_be_bytes());
    let expected_events = direct_denials + FILLER_REQUEST_IDS.len() + 2;
    let mut typed_exits = 0;
    let mut refresh_denials = 0;
    let mut last_sequence = 0;
    for _ in 0..expected_events {
        let event = tokio::time::timeout(EVENT_WAIT, events.recv())
            .await
            .expect("event deadline")
            .expect("event");
        assert!(event.sequence() > last_sequence);
        last_sequence = event.sequence();
        match event {
            SessionEvent::EgressDenied { reason: EgressDenyReason::TransportFailed, .. } => {
                assert_eq!(typed_exits, 0);
                refresh_denials += 1;
            }
            SessionEvent::Exited { outcome: GuestExit::SubscriptionRefreshFailed, .. } => {
                assert_eq!(refresh_denials, 1);
                typed_exits += 1;
            }
            SessionEvent::EgressAllowed { .. }
            | SessionEvent::EgressDenied { reason: EgressDenyReason::HostNotAllowed, .. } => {}
            other => panic!("unexpected saturation event: {other:?}"),
        }
    }
    assert_eq!(refresh_denials, 1);
    assert_eq!(typed_exits, 1);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn saturated_egress_decisions_reply_with_typed_denials_and_recover_after_drain() {
    const FILLER_REQUEST_IDS: [u64; 2] = [1, 2];
    const FIRST_SATURATED_REQUEST_ID: u64 = 3;
    const REPLY_FRAMES: usize = 1;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    let fixture = Fixture::new(None);
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let log = Arc::clone(&fixture.log);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let direct_denials = SESSION_EVENT_QUEUE_CAPACITY
        - EMERGENCY_EVENT_RESERVATION
        - TERMINAL_EVENT_RESERVATION
        - TRUNCATION_EVENT_RESERVATION;
    assert!(direct_denials > 0);
    let host = EgressHost::try_from(TEST_EGRESS_HOST.to_owned()).expect("host");
    for _ in 0..direct_denials {
        session
            .record_egress_denial(host.clone(), EgressDenyReason::HostNotAllowed)
            .expect("fill event queue");
    }
    let queue_request = |request_id| {
        queue_egress_frame(
            &session,
            &nonce,
            &frames,
            &available,
            request_id,
            egress_request_with_credit(
                "https://allowed.example.test/",
                b"fake capability",
                TEST_EGRESS_MAILBOX_CREDITS,
            ),
        );
    };
    for request_id in FILLER_REQUEST_IDS {
        queue_request(request_id);
        let reply = wait_for_egress_frames(&replies, request_id, REPLY_FRAMES).await;
        assert_eq!(reply.len(), REPLY_FRAMES);
        assert_eq!(&reply[0][..STATUS_BYTES], &TEST_EGRESS_OK_STATUS.to_be_bytes());
    }
    let refusal_id = FIRST_SATURATED_REQUEST_ID + EGRESS_DECISION_EVENT_RESERVATION as u64;
    let saturated_requests = FIRST_SATURATED_REQUEST_ID..refusal_id;
    for request_id in saturated_requests.clone() {
        queue_request(request_id);
    }
    for request_id in saturated_requests {
        let reply = wait_for_egress_frames(&replies, request_id, REPLY_FRAMES).await;
        assert_eq!(reply.len(), REPLY_FRAMES);
        assert_eq!(&reply[0][..STATUS_BYTES], &REAL_GATEWAY_UNAVAILABLE_STATUS.to_be_bytes());
    }
    queue_request(refusal_id);
    let refusal = wait_for_egress_frames(&replies, refusal_id, REPLY_FRAMES).await;
    assert_eq!(refusal.len(), REPLY_FRAMES);
    assert_eq!(&refusal[0][..STATUS_BYTES], &REAL_GATEWAY_UNAVAILABLE_STATUS.to_be_bytes());
    {
        let entries = log.lock().expect("log");
        assert!(!entries.is_empty());
        assert!(!entries.contains(&"backend_stop"));
    }
    let expected_events =
        direct_denials + FILLER_REQUEST_IDS.len() + EGRESS_DECISION_EVENT_RESERVATION + 1;
    assert_eq!(events.len(), expected_events);
    let mut timed_out = 0;
    let mut refused = 0;
    let mut last_sequence = 0;
    for _ in 0..expected_events {
        let event = tokio::time::timeout(EVENT_WAIT, events.recv())
            .await
            .expect("event deadline")
            .expect("event");
        assert!(event.sequence() > last_sequence);
        last_sequence = event.sequence();
        match event {
            SessionEvent::EgressDenied { reason: EgressDenyReason::TransportFailed, .. } => {
                timed_out += 1;
            }
            SessionEvent::EgressDenied { reason: EgressDenyReason::FlowLimit, .. } => {
                refused += 1;
            }
            SessionEvent::EgressAllowed { .. }
            | SessionEvent::EgressDenied { reason: EgressDenyReason::HostNotAllowed, .. } => {}
            other => panic!("unexpected saturation event: {other:?}"),
        }
    }
    assert_eq!(timed_out, EGRESS_DECISION_EVENT_RESERVATION);
    assert_eq!(refused, 1);
    let resumed_id = refusal_id + 1;
    queue_request(resumed_id);
    let resumed = wait_for_egress_frames(&replies, resumed_id, REPLY_FRAMES).await;
    assert_eq!(resumed.len(), REPLY_FRAMES);
    assert_eq!(&resumed[0][..STATUS_BYTES], &TEST_EGRESS_OK_STATUS.to_be_bytes());
    let event = tokio::time::timeout(EVENT_WAIT, events.recv())
        .await
        .expect("resumed decision deadline")
        .expect("resumed decision");
    assert!(matches!(event, SessionEvent::EgressAllowed { .. }));
    {
        let entries = log.lock().expect("log");
        assert!(!entries.is_empty());
        assert!(!entries.contains(&"backend_stop"));
    }
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn excess_egress_flows_report_refusals_and_only_stalled_replies_stop_session() {
    const FLOW_CAPACITY: usize = 8;
    const EXIT_DEADLINE: Duration = Duration::from_millis(500);
    const STALL_DEADLINE: Duration = Duration::from_secs(3);
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"pending capability",
        "account_id": "101",
        "url": "https://api.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    for (count, early_backend_exit, block_writes) in [
        (FLOW_CAPACITY, true, true),
        (FLOW_CAPACITY + 1, true, true),
        (FLOW_CAPACITY + 1, false, true),
        (FLOW_CAPACITY + 2, true, false),
    ] {
        let payloads = (0..count)
            .map(|_| egress_json_with_credit(payload.clone(), TEST_EGRESS_MAILBOX_CREDITS))
            .collect();
        let fixture =
            Fixture::new_with_egress_payloads(None, 0, OUTPUT_BYTES, Vec::new(), payloads);
        fixture.egress_write_blocked.store(block_writes, Ordering::Release);
        let services = SessionServices::new(
            Arc::clone(&fixture.backend_service),
            Arc::clone(&fixture.record_service),
            Arc::new(PendingGateway { started: Arc::new(Notify::new()) }),
            Arc::clone(&fixture.transport_service),
            Arc::clone(&fixture.clock_service),
        );
        let drained = Arc::clone(&fixture.frames_drained);
        let early_exit = Arc::clone(&fixture.early_exit);
        let exit_notify = Arc::clone(&fixture.exit_notify);
        let blocked = Arc::clone(&fixture.egress_write_blocked);
        let (session, mut events) =
            MicroVmSession::start(fixture.spec, services).await.expect("start");
        tokio::time::timeout(EXIT_DEADLINE, drained.notified()).await.expect("requests consumed");
        for _ in FLOW_CAPACITY..count {
            let refusal = tokio::time::timeout(EXIT_DEADLINE, events.recv())
                .await
                .expect("refusal deadline")
                .expect("refusal event");
            assert!(matches!(
                refusal,
                SessionEvent::EgressDenied { reason: EgressDenyReason::FlowLimit, .. }
            ));
        }
        if count == FLOW_CAPACITY {
            assert!(events.try_recv().is_err());
        }
        if early_backend_exit {
            early_exit.store(true, Ordering::Release);
            exit_notify.notify_one();
        } else {
            let stalled = tokio::time::timeout(STALL_DEADLINE, events.recv())
                .await
                .expect("socket stall deadline")
                .expect("socket stall event");
            assert!(matches!(
                stalled,
                SessionEvent::EgressDenied { reason: EgressDenyReason::SocketStalled, .. }
            ));
        }
        let exit = tokio::time::timeout(
            if early_backend_exit { EXIT_DEADLINE } else { STALL_DEADLINE },
            events.recv(),
        )
        .await
        .expect("exit deadline")
        .expect("exit event");
        if early_backend_exit {
            assert!(matches!(
                exit,
                SessionEvent::Exited {
                    outcome: GuestExit::Failed { stage: MicroVmStage::Stream },
                    ..
                }
            ));
        } else {
            assert!(matches!(
                exit,
                SessionEvent::Exited {
                    outcome: GuestExit::HostRejected { cause },
                    ..
                } if cause.phase == MicroVmStage::Egress
                    && cause.source == HostFailureSource::Refused(
                        MicroVmRefusal::EgressSocketStalled,
                    )
            ));
        }
        blocked.store(false, Ordering::Release);
        session.stop(STOP_GRACE).await.expect("stop");
    }
}

#[tokio::test]
async fn full_run_stream_does_not_block_excess_flow_monitoring() {
    const FLOW_CAPACITY: usize = 8;
    const FIRST_REFUSAL_SEQUENCE: u64 = FLOW_CAPACITY as u64 + 1;
    const COMPLETED_REFUSALS: usize = 2;
    const BLOCKED_REFUSALS: usize = 2;
    const EXIT_DEADLINE: Duration = Duration::from_millis(500);
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"pending capability",
        "account_id": "101",
        "url": "https://api.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    let initial = (0..FLOW_CAPACITY)
        .map(|_| egress_json_with_credit(payload.clone(), TEST_EGRESS_MAILBOX_CREDITS))
        .collect();
    let fixture = Fixture::new_with_egress_payloads(None, 0, OUTPUT_BYTES, Vec::new(), initial);
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::new(PendingGateway { started: Arc::new(Notify::new()) }),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let drained = Arc::clone(&fixture.frames_drained);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let replies = Arc::clone(&fixture.egress_replies);
    let blocked = Arc::clone(&fixture.egress_write_blocked);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let log = Arc::clone(&fixture.log);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    tokio::time::timeout(EXIT_DEADLINE, drained.notified()).await.expect("initial requests");
    let host = EgressHost::try_from(TEST_EGRESS_HOST.to_owned()).expect("host");
    let saturated = SESSION_EVENT_QUEUE_CAPACITY
        - EMERGENCY_EVENT_RESERVATION
        - TERMINAL_EVENT_RESERVATION
        - TRUNCATION_EVENT_RESERVATION;
    assert!(saturated > COMPLETED_REFUSALS);
    for _ in 0..saturated {
        session
            .record_egress_denial(host.clone(), EgressDenyReason::HostNotAllowed)
            .expect("fill run stream");
    }
    let guest_nonce = nonce.lock().expect("guest nonce").expect("installed nonce");
    let send_request = |sequence| {
        let frame = GuestFrame::new(
            GuestChannel::Egress,
            session.description().session_id.clone(),
            guest_nonce,
            sequence,
            egress_json_with_credit(payload.clone(), TEST_EGRESS_MAILBOX_CREDITS),
            agents::microvm::protocol::FrameLimits::default(),
        )
        .expect("request frame");
        frames.lock().expect("frames").push_back(frame);
        available.notify_one();
    };
    for index in 0..COMPLETED_REFUSALS {
        send_request(FIRST_REFUSAL_SEQUENCE + index as u64);
        tokio::time::timeout(EXIT_DEADLINE, async {
            while replies.lock().expect("replies").len() <= index {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("completed refusal reply");
    }
    assert_eq!(events.len(), SESSION_EVENT_QUEUE_CAPACITY - EMERGENCY_EVENT_RESERVATION);
    blocked.store(true, Ordering::Release);
    for index in COMPLETED_REFUSALS..COMPLETED_REFUSALS + BLOCKED_REFUSALS + 1 {
        send_request(FIRST_REFUSAL_SEQUENCE + index as u64);
    }
    tokio::time::timeout(EXIT_DEADLINE, async {
        while !frames.lock().expect("frames").is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("excess requests consumed");
    tokio::time::timeout(EXIT_DEADLINE, async {
        while !log.lock().expect("log").contains(&"backend_stop") {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("monitor stopped backend with full run stream");
    let mut flow_limited = 0;
    let mut socket_stalled = 0;
    let mut exited = 0;
    let mut last_sequence = 0;
    for _ in 0..SESSION_EVENT_QUEUE_CAPACITY - EGRESS_DECISION_EVENT_RESERVATION {
        let event = tokio::time::timeout(EXIT_DEADLINE, events.recv())
            .await
            .expect("event deadline")
            .expect("event");
        assert!(event.sequence() > last_sequence);
        last_sequence = event.sequence();
        match event {
            SessionEvent::EgressDenied { reason: EgressDenyReason::FlowLimit, .. } => {
                flow_limited += 1;
            }
            SessionEvent::EgressDenied { reason: EgressDenyReason::SocketStalled, .. } => {
                socket_stalled += 1;
            }
            SessionEvent::Exited { outcome: GuestExit::HostRejected { cause }, .. }
                if cause.phase == MicroVmStage::Egress
                    && cause.source
                        == HostFailureSource::Refused(MicroVmRefusal::EgressSocketStalled) =>
            {
                exited += 1;
            }
            SessionEvent::EgressDenied { reason: EgressDenyReason::HostNotAllowed, .. } => {}
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(flow_limited, COMPLETED_REFUSALS + BLOCKED_REFUSALS + 1);
    assert_eq!(socket_stalled, 1);
    assert_eq!(exited, 1);
    assert!(events.try_recv().is_err());
    blocked.store(false, Ordering::Release);
    drop(events);
    drop(session);
}

#[tokio::test]
async fn long_non_sse_gateway_response_completes_without_stopping_session() {
    const REQUEST_ID: u64 = 1;
    const REPLY_FRAMES: usize = 1;
    const OK_STATUS: u16 = 200;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    const RESPONSE_HEADER_BYTES: usize = STATUS_BYTES + std::mem::size_of::<u32>();
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"fake capability",
        "account_id": "101",
        "url": "https://allowed.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    let mut fixture = Fixture::new_with_egress_payloads_and_frames_and_runtime(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
        Vec::new(),
        SLOW_EGRESS_RUNTIME,
    );
    let started = Arc::new(Notify::new());
    fixture.gateway_service = Arc::new(SlowCompleteGateway {
        inner: FakeGateway {
            log: Arc::clone(&fixture.log),
            request_failure: false,
            expected_account: None,
        },
        started: Arc::clone(&started),
    });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    tokio::time::timeout(EVENT_WAIT, started.notified()).await.expect("egress started");
    tokio::time::pause();
    let event = tokio::time::timeout(SLOW_EGRESS_RUNTIME, events.recv())
        .await
        .expect("egress event deadline")
        .expect("egress event");
    tokio::time::resume();
    assert!(matches!(event, SessionEvent::EgressAllowed { .. }));
    let frames = wait_for_egress_frames(&replies, REQUEST_ID, REPLY_FRAMES).await;
    assert_eq!(frames.len(), REPLY_FRAMES);
    assert_eq!(&frames[0][..STATUS_BYTES], &OK_STATUS.to_be_bytes());
    assert_eq!(&frames[0][RESPONSE_HEADER_BYTES..], b"ok");
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn unavailable_gateway_replies_without_stopping_session() {
    const UNAVAILABLE_STATUS: u16 = 503;
    const REQUEST_ID: u64 = 1;
    const REPLY_FRAMES: usize = 1;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"fake capability",
        "account_id": "101",
        "url": "https://allowed.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    let mut fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    fixture.gateway_service = Arc::new(FakeGateway {
        log: Arc::clone(&fixture.log),
        request_failure: true,
        expected_account: None,
    });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let frames = wait_for_egress_frames(&replies, REQUEST_ID, REPLY_FRAMES).await;
    assert_eq!(frames.len(), REPLY_FRAMES);
    assert_eq!(&frames[0][..STATUS_BYTES], &UNAVAILABLE_STATUS.to_be_bytes());
    let event = events.recv().await.expect("gateway failure event");
    assert!(matches!(
        event,
        SessionEvent::EgressDenied { reason: EgressDenyReason::TransportFailed, .. }
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn timed_out_gateway_replies_before_stopping_session() {
    const UNAVAILABLE_STATUS: u16 = 503;
    const REQUEST_ID: u64 = 1;
    const REPLY_FRAMES: usize = 1;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"fake capability",
        "account_id": "101",
        "url": "https://allowed.example.test/",
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    let mut fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    fixture.gateway_service = Arc::new(TimedOutGateway {
        inner: FakeGateway {
            log: Arc::clone(&fixture.log),
            request_failure: false,
            expected_account: None,
        },
    });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let frames = wait_for_egress_frames(&replies, REQUEST_ID, REPLY_FRAMES).await;
    assert_eq!(frames.len(), REPLY_FRAMES);
    assert_eq!(&frames[0][..STATUS_BYTES], &UNAVAILABLE_STATUS.to_be_bytes());
    let event = events.recv().await.expect("gateway timeout event");
    assert!(matches!(
        event,
        SessionEvent::EgressDenied { reason: EgressDenyReason::TransportFailed, .. }
    ));
    session.stop(STOP_GRACE).await.expect("stop");
}

async fn real_gateway_failure_replies_and_keeps_concurrent_peer(mode: GatewayFailureMode) {
    const FAILURE_REQUEST_ID: u64 = 1;
    const CONCURRENT_REQUEST_ID: u64 = 2;
    const FOLLOWUP_REQUEST_ID: u64 = 3;
    const STATUS_BYTES: usize = std::mem::size_of::<u16>();
    let fixture = Fixture::new(None);
    let capability = Arc::new(Mutex::new(Vec::new()));
    let started = Arc::new(Notify::new());
    let gateway = Arc::new(CapturingGateway {
        inner: ProviderSessionGateway::with_components(
            EgressPolicy::new(vec![
                AllowedHost::new(SETUP_ALLOWED_HOST, vec![EgressMethod::Get])
                    .expect("allowed host"),
            ]),
            Arc::new(NoCredentials),
            Arc::new(RealGatewayResolver),
            Arc::new(SelectiveHttpTransport { mode, started: Arc::clone(&started) }),
        ),
        capability: Arc::clone(&capability),
    });
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        gateway,
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, mut events) = MicroVmSession::start(fixture.spec, services).await.expect("start");
    let capability = capability.lock().expect("capability").clone();
    assert!(!capability.is_empty());
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        FAILURE_REQUEST_ID,
        egress_request_with_credit(
            REAL_GATEWAY_FAILURE_URL,
            &capability,
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    tokio::time::timeout(EVENT_WAIT, started.notified()).await.expect("failing exchange started");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        CONCURRENT_REQUEST_ID,
        egress_request_with_credit(
            REAL_GATEWAY_SUCCESS_URL,
            &capability,
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    let concurrent =
        wait_for_egress_frames(&replies, CONCURRENT_REQUEST_ID, REAL_GATEWAY_REPLY_COUNT).await;
    assert_eq!(concurrent.len(), REAL_GATEWAY_REPLY_COUNT);
    assert_eq!(&concurrent[0][..STATUS_BYTES], &TEST_EGRESS_OK_STATUS.to_be_bytes());
    if matches!(mode, GatewayFailureMode::Timeout) {
        tokio::time::pause();
        tokio::time::advance(EGRESS_FIRST_REPLY_TIMEOUT).await;
        tokio::time::resume();
    }
    let failed =
        wait_for_egress_frames(&replies, FAILURE_REQUEST_ID, REAL_GATEWAY_REPLY_COUNT).await;
    assert_eq!(failed.len(), REAL_GATEWAY_REPLY_COUNT);
    assert_eq!(&failed[0][..STATUS_BYTES], &REAL_GATEWAY_UNAVAILABLE_STATUS.to_be_bytes());
    let mut allowed = 0;
    let mut denied = 0;
    for _ in 0..REAL_GATEWAY_DECISION_COUNT {
        let event = tokio::time::timeout(EVENT_WAIT, events.recv())
            .await
            .expect("decision deadline")
            .expect("decision event");
        match event {
            SessionEvent::EgressAllowed { host, status, .. }
                if host.as_str() == SETUP_ALLOWED_HOST && status == TEST_EGRESS_OK_STATUS =>
            {
                allowed += 1;
            }
            SessionEvent::EgressDenied { host, reason, .. }
                if host.as_str() == SETUP_ALLOWED_HOST
                    && reason == EgressDenyReason::TransportFailed =>
            {
                denied += 1;
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(allowed, 1);
    assert_eq!(denied, 1);
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        FOLLOWUP_REQUEST_ID,
        egress_request_with_credit(
            REAL_GATEWAY_SUCCESS_URL,
            &capability,
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    let followup =
        wait_for_egress_frames(&replies, FOLLOWUP_REQUEST_ID, REAL_GATEWAY_REPLY_COUNT).await;
    assert_eq!(followup.len(), REAL_GATEWAY_REPLY_COUNT);
    assert_eq!(&followup[0][..STATUS_BYTES], &TEST_EGRESS_OK_STATUS.to_be_bytes());
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn real_gateway_execute_error_answers_concurrent_request() {
    real_gateway_failure_replies_and_keeps_concurrent_peer(GatewayFailureMode::Execute).await;
}

#[tokio::test]
async fn real_gateway_execute_timeout_answers_concurrent_request() {
    real_gateway_failure_replies_and_keeps_concurrent_peer(GatewayFailureMode::Timeout).await;
}

#[tokio::test]
async fn fake_vsock_egress_allow_and_deny_reach_run_stream() {
    let payloads: Vec<Vec<u8>> = ["https://allowed.example.test/", "https://denied.example.test/"]
        .into_iter()
        .map(|url| {
            serde_json::to_vec(&serde_json::json!({
                "capability": b"fake capability",
                "account_id": "101",
                "url": url,
                "method": "GET",
                "body": [],
            }))
            .expect("request")
        })
        .collect();
    let payloads = payloads
        .into_iter()
        .map(|payload| egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS))
        .collect();
    let fixture = Fixture::new_with_egress_payloads(None, 0, OUTPUT_BYTES, Vec::new(), payloads);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let first = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("deadline")
        .expect("first");
    let second = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("deadline")
        .expect("second");
    assert!(
        matches!(first, SessionEvent::EgressAllowed { host, .. } if host.as_str() == "allowed.example.test")
    );
    assert!(matches!(second, SessionEvent::EgressDenied {
        host,
        reason: EgressDenyReason::HostNotAllowed,
        ..
    } if host.as_str() == "denied.example.test"));
    session.stop(STOP_GRACE).await.expect("stop");
}

fn egress_json_with_credit(json: Vec<u8>, credit: u32) -> Vec<u8> {
    let mut payload = vec![0];
    payload.extend_from_slice(&credit.to_be_bytes());
    payload.extend_from_slice(&json);
    payload
}

fn egress_request_with_credit(url: &str, capability: &[u8], credit: u32) -> Vec<u8> {
    egress_json_with_credit(
        serde_json::to_vec(&serde_json::json!({
            "capability": capability,
            "account_id": "101",
            "url": url,
            "method": "GET",
            "body": [],
        }))
        .expect("request"),
        credit,
    )
}

fn queue_egress_frame(
    session: &MicroVmSession,
    nonce: &Arc<Mutex<Option<[u8; HOST_NONCE_BYTES]>>>,
    frames: &Arc<Mutex<VecDeque<GuestFrame>>>,
    available: &Arc<Notify>,
    sequence: u64,
    payload: Vec<u8>,
) {
    let nonce = nonce.lock().expect("guest nonce").expect("handshake nonce");
    let frame = GuestFrame::new(
        GuestChannel::Egress,
        session.description().session_id.clone(),
        nonce,
        sequence,
        payload,
        agents::microvm::protocol::FrameLimits::default(),
    )
    .expect("guest egress frame");
    frames.lock().expect("guest frames").push_back(frame);
    available.notify_one();
}

async fn wait_for_egress_frames(
    replies: &EgressReplies,
    request_id: u64,
    count: usize,
) -> Vec<Vec<u8>> {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frames: Vec<_> = replies
                .lock()
                .expect("egress replies")
                .iter()
                .filter(|(_, payload)| payload.starts_with(&request_id.to_be_bytes()))
                .map(|(_, payload)| payload[std::mem::size_of::<u64>()..].to_vec())
                .collect();
            if frames.len() >= count {
                break frames;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("egress reply deadline")
}

#[tokio::test]
async fn host_egress_credit_preserves_slow_stream_and_fast_peer() {
    const STREAM_REQUEST_ID: u64 = 1;
    const FAST_REQUEST_ID: u64 = 2;
    const FIRST_EVENT: &[u8] = b"data: first\n\n";
    const SECOND_EVENT: &[u8] = b"data: second\n\n";
    let mut fixture = Fixture::new(None);
    let (sender, receiver) = mpsc::channel(4);
    fixture.gateway_service =
        Arc::new(StreamingGateway { streams: Mutex::new(vec![receiver].into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        STREAM_REQUEST_ID,
        egress_request_with_credit(LARGE_EGRESS_URL, b"stream capability", 1),
    );
    let header = wait_for_egress_frames(&replies, STREAM_REQUEST_ID, 1).await;
    assert_eq!(header.len(), 1);
    sender.send(Ok(Some(FIRST_EVENT.to_vec()))).await.expect("first event");
    sender.send(Ok(Some(SECOND_EVENT.to_vec()))).await.expect("second event");
    sender.send(Ok(None)).await.expect("completion");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        FAST_REQUEST_ID,
        egress_request_with_credit("https://allowed.example.test/", b"stream capability", 1),
    );
    let fast = wait_for_egress_frames(&replies, FAST_REQUEST_ID, 1).await;
    assert_eq!(fast.len(), 1);
    assert_eq!(fast[0], [&200_u16.to_be_bytes()[..], &2_u32.to_be_bytes()[..], b"ok"].concat());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(wait_for_egress_frames(&replies, STREAM_REQUEST_ID, 1).await.len(), 1);
    for (sequence, expected_count) in [(3, 2), (4, 3), (5, 4)] {
        let mut credit = vec![1];
        credit.extend_from_slice(&STREAM_REQUEST_ID.to_be_bytes());
        credit.extend_from_slice(&1_u32.to_be_bytes());
        queue_egress_frame(&session, &nonce, &frames, &available, sequence, credit);
        let observed = wait_for_egress_frames(&replies, STREAM_REQUEST_ID, expected_count).await;
        assert_eq!(observed.len(), expected_count);
    }
    let observed = wait_for_egress_frames(&replies, STREAM_REQUEST_ID, 4).await;
    assert_eq!(&observed[0], &[&200_u16.to_be_bytes()[..], &u32::MAX.to_be_bytes()[..]].concat());
    assert_eq!(observed[3], vec![0]);
    let data: Vec<u8> =
        observed[1..3].iter().flat_map(|frame| frame[1..].iter().copied()).collect();
    assert!(!data.is_empty());
    assert_eq!(data, [FIRST_EVENT, SECOND_EVENT].concat());
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_egress_cancel_releases_nine_abandoned_slots_before_tenth_request() {
    const ABANDONED_REQUESTS: usize = 9;
    let mut fixture = Fixture::new(None);
    let (senders, receivers): (Vec<_>, Vec<_>) =
        (0..ABANDONED_REQUESTS).map(|_| mpsc::channel(1)).unzip();
    assert_eq!(senders.len(), ABANDONED_REQUESTS);
    fixture.gateway_service = Arc::new(StreamingGateway { streams: Mutex::new(receivers.into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    for (index, sender) in senders.iter().enumerate() {
        let request_id = (index * 2 + 1) as u64;
        queue_egress_frame(
            &session,
            &nonce,
            &frames,
            &available,
            request_id,
            egress_request_with_credit(LARGE_EGRESS_URL, b"stream capability", 1),
        );
        let header = wait_for_egress_frames(&replies, request_id, 1).await;
        assert_eq!(header.len(), 1);
        assert_eq!(&header[0], &[&200_u16.to_be_bytes()[..], &u32::MAX.to_be_bytes()[..]].concat());
        let mut cancel = vec![2];
        cancel.extend_from_slice(&request_id.to_be_bytes());
        queue_egress_frame(&session, &nonce, &frames, &available, request_id + 1, cancel);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !sender.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("abandoned upstream released");
    }
    assert_eq!(senders.iter().filter(|sender| sender.is_closed()).count(), ABANDONED_REQUESTS);
    let tenth_id = (ABANDONED_REQUESTS * 2 + 1) as u64;
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        tenth_id,
        egress_request_with_credit("https://allowed.example.test/", b"stream capability", 1),
    );
    let response = wait_for_egress_frames(&replies, tenth_id, 1).await;
    assert_eq!(response.len(), 1);
    assert_eq!(response[0], [&200_u16.to_be_bytes()[..], &2_u32.to_be_bytes()[..], b"ok"].concat());
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_egress_response_is_chunked_into_ordered_guest_frames() {
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"fake capability",
        "account_id": "101",
        "url": LARGE_EGRESS_URL,
        "method": "POST",
        "body": [],
    }))
    .expect("request");
    let fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("event deadline")
        .expect("event");
    assert!(matches!(event, SessionEvent::EgressAllowed { .. }));
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frames = replies.lock().expect("replies").clone();
            if frames.len() >= 3 {
                break frames;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("chunk deadline");
    assert!(frames.len() >= 3);
    assert!(frames.windows(2).all(|pair| pair[0].0 < pair[1].0));
    let first = &frames[0].1;
    assert!(first.len() >= 14);
    assert!(frames.iter().all(|(_, payload)| payload[..8] == 1_u64.to_be_bytes()));
    assert_eq!(u16::from_be_bytes([first[8], first[9]]), 200);
    assert_eq!(
        u32::from_be_bytes([first[10], first[11], first[12], first[13]]) as usize,
        LARGE_EGRESS_BYTES
    );
    let mut body = first[14..].to_vec();
    for (_, chunk) in &frames[1..] {
        body.extend_from_slice(&chunk[8..]);
    }
    assert_eq!(body.len(), LARGE_EGRESS_BYTES);
    assert!(body.iter().all(|byte| *byte == b'X'));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_egress_sends_first_stream_frame_before_completion() {
    const FIRST_EVENT: &[u8] = b"data: one\n\n";
    const STREAM_LENGTH: u32 = u32::MAX;
    const STREAM_DATA: u8 = 1;
    const STREAM_END: u8 = 0;
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"stream capability",
        "account_id": "101",
        "url": LARGE_EGRESS_URL,
        "method": "POST",
        "body": [],
    }))
    .expect("request");
    let mut fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    let (sender, receiver) = mpsc::channel(1);
    fixture.gateway_service =
        Arc::new(StreamingGateway { streams: Mutex::new(vec![receiver].into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    sender.send(Ok(Some(FIRST_EVENT.to_vec()))).await.expect("first event");
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("event deadline")
        .expect("event");
    assert!(matches!(event, SessionEvent::EgressAllowed { .. }));
    let first_frames = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frames = replies.lock().expect("replies").clone();
            if frames.len() >= 2 {
                break frames;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first stream frame deadline");
    assert_eq!(first_frames.len(), 2);
    assert_eq!(first_frames[0].1[..8], 1_u64.to_be_bytes());
    assert_eq!(first_frames[0].1[8..10], 200_u16.to_be_bytes());
    assert_eq!(first_frames[0].1[10..], STREAM_LENGTH.to_be_bytes());
    assert_eq!(first_frames[1].1[..8], 1_u64.to_be_bytes());
    assert_eq!(first_frames[1].1[8], STREAM_DATA);
    assert_eq!(&first_frames[1].1[9..], FIRST_EVENT);
    sender.send(Ok(None)).await.expect("completion");
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frames = replies.lock().expect("replies").clone();
            if frames.len() >= 3 {
                break frames;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("completion frame deadline");
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[2].1, [&1_u64.to_be_bytes()[..], &[STREAM_END]].concat());
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_egress_body_error_records_denial_and_keeps_next_request_running() {
    const STREAM_REQUEST_ID: u64 = 1;
    const NEXT_REQUEST_ID: u64 = 2;
    const STREAM_FAILED: u8 = 2;
    const FAILED_FRAMES: usize = 2;
    const NEXT_BODY: &[u8] = b"ok";
    let mut fixture = Fixture::new(None);
    let (sender, receiver) = mpsc::channel(1);
    fixture.gateway_service =
        Arc::new(StreamingGateway { streams: Mutex::new(vec![receiver].into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        STREAM_REQUEST_ID,
        egress_request_with_credit(
            LARGE_EGRESS_URL,
            b"stream capability",
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    let allowed = tokio::time::timeout(EVENT_WAIT, events.recv())
        .await
        .expect("allowed deadline")
        .expect("allowed decision");
    assert!(matches!(allowed, SessionEvent::EgressAllowed { .. }));
    let header = wait_for_egress_frames(&replies, STREAM_REQUEST_ID, 1).await;
    assert_eq!(header.len(), 1);
    sender
        .send(Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDenied,
        }))
        .await
        .expect("body failure");
    let failed = wait_for_egress_frames(&replies, STREAM_REQUEST_ID, FAILED_FRAMES).await;
    assert_eq!(failed.len(), FAILED_FRAMES);
    assert_eq!(failed[1], vec![STREAM_FAILED]);
    let denied = tokio::time::timeout(EVENT_WAIT, events.recv())
        .await
        .expect("denial deadline")
        .expect("denial decision");
    assert!(matches!(
        denied,
        SessionEvent::EgressDenied {
            host,
            reason: EgressDenyReason::TransportFailed,
            ..
        } if host.as_str() == "allowed.example.test"
    ));
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        NEXT_REQUEST_ID,
        egress_request_with_credit("https://allowed.example.test/", b"stream capability", 1),
    );
    let next = wait_for_egress_frames(&replies, NEXT_REQUEST_ID, 1).await;
    assert_eq!(next.len(), 1);
    assert_eq!(
        next[0],
        [
            &TEST_EGRESS_OK_STATUS.to_be_bytes()[..],
            &u32::try_from(NEXT_BODY.len()).expect("next body length").to_be_bytes()[..],
            NEXT_BODY,
        ]
        .concat()
    );
    let next_allowed = tokio::time::timeout(EVENT_WAIT, events.recv())
        .await
        .expect("next decision deadline")
        .expect("next allowed decision");
    assert!(matches!(next_allowed, SessionEvent::EgressAllowed { .. }));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn host_egress_completes_second_request_while_first_stream_is_open() {
    const FIRST_EVENT: &[u8] = b"data: one\n\n";
    let payloads: Vec<Vec<u8>> = [LARGE_EGRESS_URL, "https://allowed.example.test/"]
        .into_iter()
        .map(|url| {
            serde_json::to_vec(&serde_json::json!({
                "capability": b"stream capability",
                "account_id": "101",
                "url": url,
                "method": "GET",
                "body": [],
            }))
            .expect("request")
        })
        .collect();
    let payloads = payloads
        .into_iter()
        .map(|payload| egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS))
        .collect();
    let mut fixture =
        Fixture::new_with_egress_payloads(None, 0, OUTPUT_BYTES, Vec::new(), payloads);
    let (sender, receiver) = mpsc::channel(1);
    fixture.gateway_service =
        Arc::new(StreamingGateway { streams: Mutex::new(vec![receiver].into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    sender.send(Ok(Some(FIRST_EVENT.to_vec()))).await.expect("first event");
    let frames = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frames = replies.lock().expect("replies").clone();
            let first = frames
                .iter()
                .filter(|(_, payload)| payload.starts_with(&1_u64.to_be_bytes()))
                .count();
            let second = frames
                .iter()
                .filter(|(_, payload)| payload.starts_with(&2_u64.to_be_bytes()))
                .count();
            if first >= 2 && second >= 1 {
                break frames;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("second response deadline");
    assert!(frames.len() >= 3);
    let first: Vec<_> =
        frames.iter().filter(|(_, payload)| payload.starts_with(&1_u64.to_be_bytes())).collect();
    let second: Vec<_> =
        frames.iter().filter(|(_, payload)| payload.starts_with(&2_u64.to_be_bytes())).collect();
    assert_eq!(first.len(), 2);
    assert_eq!(second.len(), 1);
    assert_eq!(
        &first[0].1[8..],
        &[&200_u16.to_be_bytes()[..], &u32::MAX.to_be_bytes()[..]].concat()
    );
    assert_eq!(&first[1].1[8..], &[&[1_u8][..], FIRST_EVENT].concat());
    assert_eq!(
        &second[0].1[8..],
        &[&200_u16.to_be_bytes()[..], &2_u32.to_be_bytes()[..], b"ok"].concat()
    );
    sender.send(Ok(None)).await.expect("completion");
    let completed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let frames = replies.lock().expect("replies").clone();
            if frames
                .iter()
                .any(|(_, payload)| payload == &[&1_u64.to_be_bytes()[..], &[0_u8]].concat())
            {
                break frames;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first completion deadline");
    assert!(completed.len() >= 4);
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn saturated_egress_refuses_excess_request_and_delivers_output_and_exit() {
    const EGRESS_CONCURRENCY_LIMIT: usize = 8;
    const EGRESS_REPLY_ID_BYTES: usize = std::mem::size_of::<u64>();
    const EGRESS_OK_STATUS: u16 = 200;
    const EGRESS_CAPACITY_STATUS: u16 = 503;
    const OUTPUT_AFTER_LIMIT: &[u8] = b"output after egress limit";
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"stream capability",
        "account_id": "101",
        "url": LARGE_EGRESS_URL,
        "method": "GET",
        "body": [],
    }))
    .expect("request");
    let requests = vec![
        egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS);
        EGRESS_CONCURRENCY_LIMIT + 1
    ];
    let trailing_frames = vec![
        (GuestChannel::Stdio(StdioChannel::Stdout), OUTPUT_AFTER_LIMIT.to_vec()),
        (
            GuestChannel::Control,
            serde_json::to_vec(&GuestExit::Code { code: 0 }).expect("guest exit"),
        ),
    ];
    let mut fixture = Fixture::new_with_egress_payloads_and_frames(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        requests,
        trailing_frames,
    );
    let (senders, receivers): (Vec<_>, Vec<_>) =
        (0..EGRESS_CONCURRENCY_LIMIT).map(|_| mpsc::channel(1)).unzip();
    assert_eq!(senders.len(), EGRESS_CONCURRENCY_LIMIT);
    fixture.gateway_service = Arc::new(StreamingGateway { streams: Mutex::new(receivers.into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames_drained = Arc::clone(&fixture.frames_drained);
    let early_exit = Arc::clone(&fixture.early_exit);
    let exit_notify = Arc::clone(&fixture.exit_notify);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let responses = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let responses = replies.lock().expect("replies").clone();
            if responses.len() > EGRESS_CONCURRENCY_LIMIT {
                break responses;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("saturated response deadline");
    assert_eq!(responses.len(), EGRESS_CONCURRENCY_LIMIT + 1);
    for request_id in 1..=EGRESS_CONCURRENCY_LIMIT {
        let frames: Vec<_> = responses
            .iter()
            .filter(|(_, payload)| payload.starts_with(&(request_id as u64).to_be_bytes()))
            .collect();
        assert_eq!(frames.len(), 1);
        assert_eq!(
            &frames[0].1[EGRESS_REPLY_ID_BYTES..],
            &[&EGRESS_OK_STATUS.to_be_bytes()[..], &u32::MAX.to_be_bytes()[..]].concat()
        );
    }
    let refused: Vec<_> = responses
        .iter()
        .filter(|(_, payload)| {
            payload.starts_with(&((EGRESS_CONCURRENCY_LIMIT + 1) as u64).to_be_bytes())
        })
        .collect();
    assert_eq!(refused.len(), 1);
    assert_eq!(
        &refused[0].1[EGRESS_REPLY_ID_BYTES..],
        &[&EGRESS_CAPACITY_STATUS.to_be_bytes()[..], &0_u32.to_be_bytes()[..]].concat()
    );
    let output = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match events.recv().await {
                Some(SessionEvent::Stdout { bytes, .. }) => break bytes,
                Some(_) => {}
                None => panic!("missing output event"),
            }
        }
    })
    .await
    .expect("output deadline");
    assert_eq!(output.as_slice(), OUTPUT_AFTER_LIMIT);
    tokio::time::timeout(Duration::from_secs(2), frames_drained.notified())
        .await
        .expect("guest frames drained");
    early_exit.store(true, Ordering::Release);
    exit_notify.notify_one();
    let exit = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("exit deadline")
        .expect("exit event");
    assert!(matches!(exit, SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. }));
    session.stop(STOP_GRACE).await.expect("stop");
    drop(senders);
}

#[tokio::test]
async fn host_egress_drops_open_stream_when_session_stops() {
    let payload = serde_json::to_vec(&serde_json::json!({
        "capability": b"stream capability",
        "account_id": "101",
        "url": LARGE_EGRESS_URL,
        "method": "POST",
        "body": [],
    }))
    .expect("request");
    let mut fixture = Fixture::new_with_egress_payloads(
        None,
        0,
        OUTPUT_BYTES,
        Vec::new(),
        vec![egress_json_with_credit(payload, TEST_EGRESS_MAILBOX_CREDITS)],
    );
    let (sender, receiver) = mpsc::channel(1);
    fixture.gateway_service =
        Arc::new(StreamingGateway { streams: Mutex::new(vec![receiver].into()) });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .expect("event deadline")
        .expect("event");
    assert!(matches!(event, SessionEvent::EgressAllowed { .. }));
    session.stop(STOP_GRACE).await.expect("stop");
    tokio::time::timeout(Duration::from_secs(2), async {
        while !sender.is_closed() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("stream released after stop");
}

#[tokio::test]
async fn egress_denials_leave_truncation_and_terminal_capacity() {
    let fixture = Fixture::new(None);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let available = SESSION_EVENT_QUEUE_CAPACITY
        - EMERGENCY_EVENT_RESERVATION
        - TERMINAL_EVENT_RESERVATION
        - TRUNCATION_EVENT_RESERVATION;
    assert!(available > 0);
    let host = EgressHost::try_from(TEST_EGRESS_HOST.to_owned()).expect("host");
    for _ in 0..available {
        session
            .record_egress_denial(host.clone(), EgressDenyReason::HostNotAllowed)
            .expect("denial");
    }
    assert!(session.record_egress_denial(host, EgressDenyReason::HostNotAllowed).is_err());
    session.stop(STOP_GRACE).await.expect("stop");
    for _ in 0..available {
        assert!(matches!(events.recv().await, Some(SessionEvent::EgressDenied { .. })));
    }
    assert!(matches!(events.recv().await, Some(SessionEvent::Exited { .. })));
}

#[tokio::test]
async fn saturated_event_queue_fails_session_with_terminal_evidence() {
    let fixture = Fixture::new_with_stream(None, UNCONSUMED_EVENT_COUNT);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    tokio::time::sleep(QUEUE_FILL_WAIT).await;
    let mut output_count = 0;
    let mut truncation = None;
    let mut last_sequence = 0;
    loop {
        let event = tokio::time::timeout(CONTAINED_WAIT, events.recv())
            .await
            .expect("event deadline")
            .expect("event");
        match event {
            SessionEvent::Stdout { sequence, bytes } => {
                assert!(sequence > last_sequence);
                last_sequence = sequence;
                assert_eq!(bytes.as_slice().len(), STREAM_FRAME_BYTES);
                output_count += 1;
            }
            SessionEvent::OutputTruncated { sequence, dropped_bytes } => {
                assert!(sequence > last_sequence);
                assert!(truncation.is_none());
                last_sequence = sequence;
                truncation = Some(dropped_bytes);
            }
            SessionEvent::Exited { sequence, outcome: GuestExit::HostRejected { cause } }
                if cause.phase == MicroVmStage::Stream
                    && cause.source == HostFailureSource::Failed(None) =>
            {
                assert!(sequence > last_sequence);
                break;
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    assert_eq!(
        output_count,
        SESSION_EVENT_QUEUE_CAPACITY
            - EMERGENCY_EVENT_RESERVATION
            - TERMINAL_EVENT_RESERVATION
            - TRUNCATION_EVENT_RESERVATION
    );
    assert_eq!(truncation, Some(STREAM_FRAME_BYTES as u64));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn empty_guest_frames_on_unsupported_channels_fail_the_session() {
    let channels = [GuestChannel::Stdio(StdioChannel::Stdin), GuestChannel::Mcp];
    assert!(!channels.is_empty());
    for channel in channels {
        let fixture = Fixture::new_with_output_frames(None, 0, OUTPUT_BYTES, vec![channel]);
        let (session, mut events) =
            MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
        let terminal = tokio::time::timeout(CONTAINED_WAIT, events.recv())
            .await
            .expect("terminal deadline")
            .expect("terminal event");
        assert!(matches!(
            terminal,
            SessionEvent::Exited { outcome: GuestExit::HostRejected { cause }, .. }
                if cause.phase == MicroVmStage::Stream
                    && cause.source == HostFailureSource::Refused(MicroVmRefusal::InvalidGuestProtocol)
        ));
        session.stop(STOP_GRACE).await.expect("stop");
        assert!(events.try_recv().is_err());
    }
}

#[tokio::test]
async fn empty_guest_frame_flood_emits_truncation_and_lost_exit() {
    let channels = vec![GuestChannel::Stdio(StdioChannel::Stdout); EMPTY_FRAME_FLOOD_COUNT];
    assert!(!channels.is_empty());
    assert!(EMPTY_FRAME_FLOOD_COUNT as u64 > EMPTY_FRAME_OUTPUT_LIMIT);
    let fixture = Fixture::new_with_output_frames(None, 0, EMPTY_FRAME_OUTPUT_LIMIT, channels);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    let truncated = tokio::time::timeout(CONTAINED_WAIT, events.recv())
        .await
        .expect("truncation deadline")
        .expect("truncation event");
    let terminal = tokio::time::timeout(CONTAINED_WAIT, events.recv())
        .await
        .expect("terminal deadline")
        .expect("terminal event");
    let SessionEvent::OutputFrameLimitExceeded { sequence: truncation_sequence } = truncated else {
        panic!("expected truncation");
    };
    let SessionEvent::Exited {
        sequence: exit_sequence,
        outcome: GuestExit::HostRejected { cause },
    } = terminal
    else {
        panic!("expected lost exit");
    };
    assert_eq!(cause.phase, MicroVmStage::Stream);
    assert_eq!(cause.source, HostFailureSource::Failed(None));
    assert!(truncation_sequence < exit_sequence);
    session.stop(STOP_GRACE).await.expect("stop");
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn empty_output_at_queue_bound_preserves_successful_terminal_evidence() {
    let available = SESSION_EVENT_QUEUE_CAPACITY
        - EMERGENCY_EVENT_RESERVATION
        - TERMINAL_EVENT_RESERVATION
        - TRUNCATION_EVENT_RESERVATION;
    assert!(available > 0);
    let fixture = Fixture::new_with_output_frames(
        None,
        available,
        OUTPUT_BYTES,
        vec![GuestChannel::Stdio(StdioChannel::Stdout), GuestChannel::Stdio(StdioChannel::Stderr)],
    );
    let frames_drained = Arc::clone(&fixture.frames_drained);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    tokio::time::timeout(CONTAINED_WAIT, frames_drained.notified())
        .await
        .expect("empty frames processed");
    session.stop(STOP_GRACE).await.expect("stop");
    for _ in 0..available {
        assert!(matches!(
            tokio::time::timeout(CONTAINED_WAIT, events.recv()).await.expect("stdout deadline"),
            Some(SessionEvent::Stdout { .. })
        ));
    }
    assert!(matches!(
        tokio::time::timeout(CONTAINED_WAIT, events.recv()).await.expect("terminal deadline"),
        Some(SessionEvent::Exited { outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE }, .. })
    ));
    assert!(events.try_recv().is_err());
}

#[cfg(target_os = "linux")]
fn proc_start_ticks(pid: u32) -> u64 {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).expect("process stat");
    stat.rsplit_once(')')
        .expect("process fields")
        .1
        .split_whitespace()
        .nth(PROC_START_FIELD_INDEX)
        .expect("start ticks")
        .parse()
        .expect("start number")
}

#[cfg(target_os = "linux")]
fn recovery_identity(
    session: &MicroVmSessionId,
    vm_pid: u32,
    vm_start: u64,
    sidecar_pid: u32,
    sidecar_start: u64,
    path: &Path,
) -> String {
    let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id").expect("boot id");
    let backend = serde_json::json!({
        "boot_id": boot_id.trim(),
        "vm": { "pid": vm_pid, "start_ticks": vm_start },
        "virtiofsd": { "pid": sidecar_pid, "start_ticks": sidecar_start },
        "runtime_directory": path,
        "api_socket": path.join("api.sock"),
        "vsock_socket": path.join("vsock.sock"),
        "virtiofs_socket": path.join("virtiofs.sock"),
    })
    .to_string();
    serde_json::json!({
        "session_id": session.as_str(),
        "run_fence": FENCE,
        "backend": backend,
    })
    .to_string()
}

#[cfg(target_os = "linux")]
fn proven_recovery_identity(
    session: &MicroVmSessionId,
    vm_pid: u32,
    sidecar_pid: u32,
    path: &Path,
) -> String {
    let mut identity: serde_json::Value = serde_json::from_str(&recovery_identity(
        session,
        vm_pid,
        proc_start_ticks(vm_pid),
        sidecar_pid,
        proc_start_ticks(sidecar_pid),
        path,
    ))
    .expect("session identity");
    let mut backend: serde_json::Value =
        serde_json::from_str(identity["backend"].as_str().expect("backend identity"))
            .expect("backend proof");
    for (role, pid) in [("vm", vm_pid), ("virtiofsd", sidecar_pid)] {
        let process: serde_json::Value = serde_json::from_str(
            &agents::process_identity_json_for_test(pid).expect("live process identity"),
        )
        .expect("process identity");
        assert!(process["executable"].is_object());
        backend[role]["executable"] = process["executable"].clone();
        backend[role]["boot_id"] = process["boot_id"].clone();
    }
    identity["backend"] = serde_json::json!(backend.to_string());
    identity.to_string()
}

#[cfg(target_os = "linux")]
enum RecoveryDirectoryFormat {
    Short,
    Full,
}

#[cfg(target_os = "linux")]
fn assert_recovery_reaps_proven_processes_and_removes_runtime_and_scratch(
    directory_format: RecoveryDirectoryFormat,
) {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let mut vm = std::process::Command::new("sleep").arg("30").spawn().expect("vm child");
    let mut sidecar = std::process::Command::new("sleep").arg("30").spawn().expect("sidecar child");
    let runtime_root = fixture._root.path().join("runtime");
    fs::create_dir(&runtime_root).expect("runtime root");
    let directory_name = match directory_format {
        RecoveryDirectoryFormat::Short => &id.as_str()[..SESSION_DIRECTORY_ID_BYTES],
        RecoveryDirectoryFormat::Full => id.as_str(),
    };
    let runtime = runtime_root.join(directory_name);
    fs::create_dir(&runtime).expect("runtime session");
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).expect("runtime mode");
    fs::write(runtime.join("virtiofs.sock.pid"), b"stale").expect("stale pid lock");
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    write_scratch_usage(&scratch.scratch_path(), EXT4_BLOCK_COUNT);
    let scratch_path = scratch.scratch_path();
    let mut description = fixture.spec.description().clone();
    description.state = MicroVmState::Booting;
    let record = MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: proven_recovery_identity(&id, vm.id(), sidecar.id(), &runtime),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    let processes = [vm.id(), sidecar.id()];
    assert_eq!(processes.iter().filter(|pid| proc_start_ticks(**pid) > 0).count(), 2);
    let report = NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("recover");
    assert!(report.residue.is_empty());
    assert!(report.guest_stopped && report.sidecars_reaped && report.overlay_removed);
    assert!(!runtime.exists());
    assert!(!scratch_path.exists());
    let _ = vm.wait();
    let _ = sidecar.wait();
}

#[cfg(target_os = "linux")]
#[test]
fn recovery_reaps_proven_processes_and_removes_runtime_and_scratch() {
    assert_recovery_reaps_proven_processes_and_removes_runtime_and_scratch(
        RecoveryDirectoryFormat::Short,
    );
}

#[cfg(target_os = "linux")]
#[test]
fn recovery_reaps_proven_processes_from_legacy_full_session_directory() {
    assert_recovery_reaps_proven_processes_and_removes_runtime_and_scratch(
        RecoveryDirectoryFormat::Full,
    );
}

#[cfg(target_os = "linux")]
fn assert_unrelated_processes_survive_blank_scratch_recovery(previous_boot: bool) {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let runtime_root = fixture._root.path().join("runtime");
    fs::create_dir(&runtime_root).expect("runtime root");
    let runtime = runtime_root.join(&id.as_str()[..SESSION_DIRECTORY_ID_BYTES]);
    fs::create_dir(&runtime).expect("runtime session");
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).expect("runtime mode");
    let scratch = ScratchLayer::create(
        &id,
        &fixture.scratch_root,
        &BaseImage::new(fixture.base_path.clone(), sha2::Sha256::digest(BASE_BYTES).into()),
        ScratchQuota::new(SCRATCH_BYTES).expect("quota"),
    )
    .expect("scratch");
    let scratch_path = scratch.scratch_path();
    let mut unrelated =
        std::process::Command::new("sleep").arg("30").spawn().expect("unrelated child");
    let mut other = std::process::Command::new("sleep").arg("30").spawn().expect("second child");
    let pid = unrelated.id();
    let other_pid = other.id();
    let start_ticks = proc_start_ticks(pid);
    let other_start_ticks = proc_start_ticks(other_pid);
    assert!(start_ticks > 0);
    assert!(other_start_ticks > 0);
    let (recorded_start, other_recorded_start) = if previous_boot {
        (start_ticks, other_start_ticks)
    } else {
        (start_ticks + 1, other_start_ticks + 1)
    };
    let mut identity: serde_json::Value = serde_json::from_str(&recovery_identity(
        &id,
        pid,
        recorded_start,
        other_pid,
        other_recorded_start,
        &runtime,
    ))
    .expect("identity");
    if previous_boot {
        let mut backend: serde_json::Value =
            serde_json::from_str(identity["backend"].as_str().expect("backend identity"))
                .expect("backend proof");
        backend["boot_id"] = serde_json::json!("different-boot-id");
        identity["backend"] = serde_json::json!(backend.to_string());
    }
    let mut description = fixture.spec.description().clone();
    description.state = MicroVmState::Ready;
    let record = MicroVmRecord {
        session: description,
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: identity.to_string(),
        scratch_path: scratch_path.to_str().expect("scratch path").to_owned(),
        worktree_identity: persisted_worktree_identity(&fixture.worktree),
        created_at_ms: 0,
        updated_at_ms: 0,
        oauth_revoked_at_ms: None,
        residue: Vec::new(),
    };
    assert!(runtime.is_dir());
    assert!(scratch_path.is_file());
    let report =
        NativeSessionBackend.recover(&record, RunAttempt::new(1)).expect("blank scratch recovery");
    assert_eq!(report.scratch_usage, ScratchUsage::Measured(0));
    assert!(report.guest_stopped);
    assert!(report.sidecars_reaped);
    assert!(report.mounts_released);
    assert!(report.overlay_removed);
    assert!(report.residue.is_empty());
    assert!(!runtime.exists());
    assert!(!scratch_path.exists());
    assert_eq!(proc_start_ticks(pid), start_ticks);
    assert_eq!(proc_start_ticks(other_pid), other_start_ticks);
    assert!(unrelated.try_wait().expect("child status").is_none());
    assert!(other.try_wait().expect("second child status").is_none());
    unrelated.kill().expect("kill unrelated child");
    other.kill().expect("kill second child");
    unrelated.wait().expect("reap unrelated child");
    other.wait().expect("reap second child");
}

#[cfg(target_os = "linux")]
#[test]
fn reused_pid_remains_running_while_blank_scratch_reconciles() {
    assert_unrelated_processes_survive_blank_scratch_recovery(false);
}

#[cfg(target_os = "linux")]
#[test]
fn previous_boot_processes_remain_running_while_blank_scratch_reconciles() {
    assert_unrelated_processes_survive_blank_scratch_recovery(true);
}

#[tokio::test]
async fn launched_process_identity_is_persisted_before_ready() {
    let fixture = Fixture::new(Some(Failure::Identity));
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    {
        let records = fixture.records.lock().expect("records");
        assert_eq!(records.len(), 1);
        assert!(records[0].process_identity.contains("fake-proven-process-identity"));
        assert!(records[0].process_identity.contains(&format!("\"run_fence\":{FENCE}")));
        let worktree: AgentWorktreeIdentity =
            serde_json::from_str(&records[0].worktree_identity).expect("recorded worktree");
        assert_eq!(worktree, fixture.worktree);
        assert_eq!(records[0].session.state, MicroVmState::Ready);
    }
    session.stop(STOP_GRACE).await.expect("stop");
}

struct LaunchGateRelease(Arc<(Mutex<bool>, Condvar)>);

impl LaunchGateRelease {
    fn release(&self) {
        let (ready, signal) = &*self.0;
        *ready.lock().expect("launch gate") = true;
        signal.notify_all();
    }
}

impl Drop for LaunchGateRelease {
    fn drop(&mut self) {
        self.release();
    }
}

#[tokio::test]
async fn dropping_start_during_pending_backend_launch_still_cleans_resources() {
    let fixture = Fixture::new(Some(Failure::PendingLaunch));
    let records = Arc::clone(&fixture.records);
    let log = Arc::clone(&fixture.log);
    let launch_gate = LaunchGateRelease(Arc::clone(&fixture.launch_gate));
    let scratch = fixture
        ._root
        .path()
        .join("scratch")
        .join(fixture.spec.description().session_id.as_str())
        .join("scratch.raw");
    let task = tokio::spawn(MicroVmSession::start(fixture.spec, fixture.services));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if log.lock().expect("log").contains(&"launch") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("pending launch");
    assert!(scratch.exists());
    task.abort();
    let _ = task.await;
    launch_gate.release();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let settled =
                records.lock().expect("records").iter().any(|row| {
                    row.session.state == MicroVmState::Failed && !row.residue.is_empty()
                });
            if settled && !scratch.exists() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("launch cleanup");
    let records = records.lock().expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.state, MicroVmState::Failed);
}

use super::measurement_harness;

struct FixedMeasurementProbe;

impl measurement_harness::ResourceProbe for FixedMeasurementProbe {
    fn snapshot(
        &self,
    ) -> measurement_harness::MeasurementResult<measurement_harness::ResourceSnapshot> {
        Ok(measurement_harness::ResourceSnapshot {
            vmm_pids: vec![std::process::id()],
            ..measurement_harness::ResourceSnapshot::default()
        })
    }
}

#[tokio::test]
async fn measured_cycle_captures_in_cycle_resource_snapshot() {
    use measurement_harness::{MeasurementClock, MicroVmCycle, MonotonicClock, SessionCycle};

    let fixture = Fixture::new_with_stream(None, 0);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    )
    .with_resource_probe(Arc::new(FixedMeasurementProbe))
    .expect("resource probe");
    cycle.run().await.expect("measured cycle");
    let snapshot = cycle.in_cycle_snapshot().expect("in-cycle snapshot").expect("handshake sample");
    assert!(!snapshot.vmm_pids.is_empty());
    assert_eq!(snapshot.vmm_pids, vec![std::process::id()]);
}

#[tokio::test]
async fn measured_cycle_captures_console_after_startup_failure() {
    use measurement_harness::{MeasurementClock, MicroVmCycle, MonotonicClock, SessionCycle};

    let fixture = Fixture::new(Some(Failure::MeasuredIdentityHandshake));
    let capture = Arc::new(Mutex::new(None));
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    )
    .with_console_capture(Arc::clone(&capture));
    assert!(cycle.run().await.is_err());
    assert_eq!(
        capture.lock().expect("console capture").as_deref(),
        Some(b"guest startup console".as_slice())
    );
}

#[tokio::test]
async fn measured_cycle_reports_owned_in_process_vm_after_stop_attempt() {
    use measurement_harness::{MeasurementClock, MicroVmCycle, MonotonicClock, SessionCycle};

    let fixture = Fixture::new_with_stream(None, 0);
    fixture.in_process_vm_active.store(true, Ordering::Release);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    )
    .with_resource_probe(Arc::new(FixedMeasurementProbe))
    .expect("resource probe");
    let outcome = cycle.run().await;
    #[cfg(target_os = "macos")]
    assert!(matches!(
        outcome,
        Err(measurement_harness::MeasurementError::Session(Error::MicroVmTeardown { .. }))
    ));
    #[cfg(not(target_os = "macos"))]
    outcome.expect("measured cycle");
    let during = cycle.in_cycle_snapshot().expect("sample").expect("handshake sample");
    assert!(during.in_process_vm_active);
    assert!(cycle.in_process_vm_active().expect("owned VM state"));
}

#[tokio::test]
async fn measured_cycle_persists_recovery_identity_before_interrupted_handshake() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new(Some(Failure::MeasuredIdentityHandshake));
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    let result = cycle.run().await;
    assert!(matches!(
        result,
        Err(MeasurementError::Session(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        }))
    ));
    let records = fixture.records.lock().expect("records");
    assert!(!records.is_empty());
    assert!(records[0].process_identity.contains("fake-proven-process-identity"));
    assert_eq!(records[0].session.state, MicroVmState::Stopped);
}

#[tokio::test]
async fn measured_cycle_uses_public_session_with_fake_services() {
    use measurement_harness::{MeasurementClock, MicroVmCycle, MonotonicClock, SessionCycle};

    let fixture = Fixture::new_with_stream(None, 0);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    let timings = cycle.run().await.expect("measured session cycle");
    assert!(timings.boot_to_handshake_ns > 0);
    assert!(timings.first_output_bytes > 0);
    assert!(timings.first_output_bytes_per_second > 0);
    assert!(timings.teardown_ns > 0);
    assert_eq!(timings.virtiofs.bytes, MEASURED_IO_BYTES);
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
    assert_eq!(fixture.records.lock().expect("records").len(), 1);
}

#[tokio::test]
async fn measured_cycle_waits_for_guest_io_completion_signal() {
    use measurement_harness::{MeasurementClock, MicroVmCycle, MonotonicClock, SessionCycle};

    let fixture = Fixture::new_with_stream(None, 0);
    let completion = Arc::clone(&fixture.measured_io_complete);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    let (result, ()) =
        tokio::time::timeout(RUNTIME, async { tokio::join!(cycle.run(), completion.notified()) })
            .await
            .expect("guest I/O completion signal");
    let timings = result.expect("measured session cycle");
    assert_eq!(timings.virtiofs.bytes, MEASURED_IO_BYTES);
    assert_guest_io_requested(&fixture.doorbell_requests.lock().expect("requests"));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_cleans_payload_after_malformed_guest_timing() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(Some(Failure::MalformedGuestTiming), 0);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    assert!(matches!(cycle.run().await, Err(MeasurementError::Invalid(_))));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_preserves_guest_failure_when_stop_fails() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(Some(Failure::MalformedGuestTiming), 0);
    fixture.stop_fails.store(true, Ordering::Release);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    let error = cycle.run().await.expect_err("guest and stop failures");
    assert!(matches!(
        error,
        MeasurementError::WithSecondary { primary, secondary }
            if matches!(*primary, MeasurementError::Invalid(_))
                && matches!(*secondary, MeasurementError::Residue(_))
    ));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_preserves_guest_failure_when_console_capture_fails() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(Some(Failure::MalformedGuestTiming), 0);
    fixture.console_fails.store(true, Ordering::Release);
    let capture = Arc::new(Mutex::new(None));
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    )
    .with_console_capture(capture);
    let error = cycle.run().await.expect_err("guest and console failures");
    assert!(matches!(
        error,
        MeasurementError::WithSecondary { primary, secondary }
            if matches!(*primary, MeasurementError::Invalid(_))
                && matches!(*secondary, MeasurementError::Session(Error::MicroVmFailed {
                    stage: MicroVmStage::Stream,
                    ..
                }))
    ));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_cleans_payload_after_host_file_mismatch() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(Some(Failure::HostIoMismatch), 0);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    assert!(matches!(cycle.run().await, Err(MeasurementError::Invalid(_))));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_preserves_preexisting_payload_file() {
    use measurement_harness::{MeasurementClock, MicroVmCycle, MonotonicClock, SessionCycle};

    let fixture = Fixture::new_with_stream(None, 0);
    let existing = fixture.worktree.canonical_path.join(MEASURED_IO_FILE);
    fs::write(&existing, b"existing payload").expect("existing file");
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    assert!(cycle.run().await.is_ok());
    assert_eq!(fs::read(&existing).expect("existing file remains"), b"existing payload");
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_cleans_payload_after_guest_protocol_error() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(Some(Failure::GuestIoProtocol), 0);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    assert!(matches!(cycle.run().await, Err(MeasurementError::Session(_))));
    assert_guest_io_requested(&fixture.doorbell_requests.lock().expect("requests"));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn measured_cycle_cleans_payload_after_guest_timeout() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(Some(Failure::GuestIoTimeout), 0);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    assert!(matches!(cycle.run().await, Err(MeasurementError::Session(_))));
    assert_guest_io_requested(&fixture.doorbell_requests.lock().expect("requests"));
    assert_measured_payload_removed(&fixture.worktree.canonical_path);
}

#[tokio::test]
async fn guest_reader_error_stops_vm_before_releasing_task_fence() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("session");
    let mut reply = DOORBELL_REPLY[..GUEST_ACK_FRAME_BYTES].to_vec();
    reply.extend_from_slice(&GUEST_INVALID_LENGTH_FRAME);
    *fixture.doorbell_reply.lock().expect("reply") = reply;
    let result = session.run_guest_task(&contained_task()).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::FrameLength {
                observed: 0,
                ..
            }),
        })
    ));
    let log = fixture.log.lock().expect("log");
    assert!(!log.is_empty());
    assert!(log.contains(&"backend_stop"));
}

#[tokio::test]
async fn signaled_guest_task_reports_nonzero_exit_and_keeps_vm_alive() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("session");
    let mut reply = DOORBELL_REPLY[..GUEST_ACK_FRAME_BYTES].to_vec();
    reply.extend_from_slice(&guest_frame(&[GUEST_EXIT_KIND, 255, 255, 255, 247, 0]));
    *fixture.doorbell_reply.lock().expect("reply") = reply;
    let result = session.run_guest_task(&contained_task()).await.expect("signaled task");
    assert_eq!(result.exit_code, 137);
    assert!(session.stop(STOP_GRACE).await.expect("stop").guest_stopped);
}

#[test]
fn task_terminal_requires_clean_guest_channel_close() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut closed = Cursor::new(Vec::<u8>::new());
    agents::microvm::task_protocol::await_close(&mut closed, deadline).expect("guest close");
    let mut trailing = Cursor::new(vec![1_u8]);
    assert!(matches!(
        agents::microvm::task_protocol::await_close(&mut trailing, deadline),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::TrailingByte {
                observed: 1
            })
        })
    ));
}

#[tokio::test]
async fn native_worker_cleanup_marker_withholds_exit_and_keeps_typed_failure()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    const CLEANUP_FAILURE_MARKER: u8 = 0;
    let (sender, mut receiver) = tokio::sync::mpsc::channel(WORKER_EVENT_QUEUE_CAPACITY);
    let reader = tokio::task::spawn_blocking(move || {
        let mut bytes = guest_frame(&[GUEST_EXIT_KIND, 0, 0, 0, 0, 0]);
        bytes.push(CLEANUP_FAILURE_MARKER);
        let stream = std::cell::RefCell::new(Cursor::new(bytes));
        let mut protocol = GuestTaskProtocol::new();
        let deadline = Instant::now() + STOP_GRACE;
        forward_worker_events(
            || protocol.next(&mut *stream.borrow_mut(), deadline),
            || agents::microvm::task_protocol::await_close(&mut *stream.borrow_mut(), deadline),
            || Ok(()),
            sender,
        );
    });
    let received = receiver.recv().await;
    assert!(received.is_some());
    assert!(matches!(
        received,
        Some(Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::CleanupFailed {
                marker: CLEANUP_FAILURE_MARKER
            }),
        }))
    ));
    assert!(receiver.recv().await.is_none());
    reader.await?;
    Ok(())
}

#[tokio::test]
async fn guest_cleanup_marker_stops_vm_and_retains_typed_cause()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    const CLEANUP_FAILURE_MARKER: u8 = 0;
    let fixture = Fixture::new(None);
    let (session, _events) = MicroVmSession::start(fixture.spec, fixture.services).await?;
    let mut reply = DOORBELL_REPLY.to_vec();
    reply.push(CLEANUP_FAILURE_MARKER);
    *fixture.doorbell_reply.lock().map_err(|_| "reply lock poisoned")? = reply;
    assert!(matches!(
        session.run_guest_task(&contained_task()).await,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskProtocol(GuestTaskProtocolViolation::CleanupFailed {
                marker: CLEANUP_FAILURE_MARKER
            }),
        })
    ));
    let log = fixture.log.lock().map_err(|_| "log lock poisoned")?;
    assert!(!log.is_empty());
    assert!(log.contains(&"backend_stop"));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn measurement_resource_probe_excludes_persistent_vz_snapshot_cache() {
    use measurement_harness::{NativeResourceProbe, ResourceProbe};

    const TEMPLATE_KEY_LENGTH: usize = 64;
    let root = tempfile::tempdir().expect("resource root");
    let scratch = root.path().join("scratch");
    let snapshot = scratch.join(agents::microvm::MACOS_SNAPSHOT_DIRECTORY);
    let template = snapshot.join("a".repeat(TEMPLATE_KEY_LENGTH));
    let leaked = scratch.join("active-session");
    fs::create_dir_all(template.join("empty-share")).expect("snapshot share");
    fs::set_permissions(&snapshot, fs::Permissions::from_mode(0o700)).expect("cache mode");
    fs::set_permissions(&template, fs::Permissions::from_mode(0o700)).expect("template mode");
    fs::set_permissions(template.join("empty-share"), fs::Permissions::from_mode(0o700))
        .expect("share mode");
    let stable_share = template.with_extension("share");
    fs::create_dir(&stable_share).expect("stable share");
    fs::set_permissions(&stable_share, fs::Permissions::from_mode(0o700))
        .expect("stable share mode");
    for name in ["state.vzvmsave", "scratch.raw", "machine-id"] {
        let path = template.join(name);
        fs::write(&path, b"cached state").expect("snapshot file");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("snapshot mode");
    }
    fs::create_dir(&leaked).expect("leaked session");
    fs::write(leaked.join("scratch.raw"), b"leaked scratch").expect("leaked file");
    let roots = Arc::new(Mutex::new(vec![root.path().to_path_buf()]));
    let probe = NativeResourceProbe { roots };
    let assert_clean_cache = |measured: &measurement_harness::ResourceSnapshot| {
        assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/active-session"));
        assert!(
            measured
                .scratch_files
                .iter()
                .any(|path| path == "0/scratch/active-session/scratch.raw")
        );
        assert!(measured.scratch_dirs.iter().all(|path| !path.contains("vm-snapshots")));
        assert!(measured.scratch_files.iter().all(|path| !path.contains("vm-snapshots")));
    };
    let measured = probe.snapshot().expect("resource snapshot");
    assert_clean_cache(&measured);

    let lock = snapshot.join(format!("{}.lock", "a".repeat(TEMPLATE_KEY_LENGTH)));
    fs::write(&lock, b"").expect("snapshot lock");
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).expect("lock mode");
    let measured = probe.snapshot().expect("resource snapshot with lock");
    assert_clean_cache(&measured);
    let orphan_share = snapshot.join(format!("{}.share", "b".repeat(TEMPLATE_KEY_LENGTH)));
    fs::create_dir(&orphan_share).expect("orphan template share");
    fs::set_permissions(&orphan_share, fs::Permissions::from_mode(0o700))
        .expect("orphan share mode");
    let measured = probe.snapshot().expect("resource snapshot with orphan share");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    assert!(measured.scratch_dirs.iter().any(|path| {
        path.ends_with(&format!("vm-snapshots/{}.share", "b".repeat(TEMPLATE_KEY_LENGTH)))
    }));
    fs::remove_dir(&orphan_share).expect("remove orphan share");
    let orphan_lock = snapshot.join(format!("{}.lock", "b".repeat(TEMPLATE_KEY_LENGTH)));
    fs::write(&orphan_lock, b"").expect("orphan snapshot lock");
    fs::set_permissions(&orphan_lock, fs::Permissions::from_mode(0o600)).expect("orphan lock mode");
    let measured = probe.snapshot().expect("resource snapshot with orphan lock");
    assert_clean_cache(&measured);
    fs::remove_file(&orphan_lock).expect("remove orphan lock");
    fs::write(stable_share.join("unexpected"), b"residue").expect("dirty stable share");
    let measured = probe.snapshot().expect("resource snapshot with dirty stable share");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    fs::remove_file(stable_share.join("unexpected")).expect("clean stable share");
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).expect("invalid lock mode");
    let measured = probe.snapshot().expect("resource snapshot with invalid lock");
    assert!(measured.scratch_files.iter().any(|path| path.ends_with(".lock")));
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).expect("restore lock mode");

    fs::write(snapshot.join("stray"), b"residue").expect("stray snapshot file");
    let measured = probe.snapshot().expect("resource snapshot with residue");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    assert!(measured.scratch_files.iter().any(|path| path == "0/scratch/vm-snapshots/stray"));

    fs::remove_file(snapshot.join("stray")).expect("remove stray file");
    fs::write(template.join("unexpected"), b"residue").expect("stray template file");
    let measured = probe.snapshot().expect("resource snapshot with template residue");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    let unexpected =
        format!("0/scratch/vm-snapshots/{}/unexpected", "a".repeat(TEMPLATE_KEY_LENGTH));
    assert!(measured.scratch_files.iter().any(|path| path == &unexpected));
    fs::remove_file(template.join("unexpected")).expect("remove template residue");
    fs::remove_file(template.join("machine-id")).expect("remove template identifier");
    let measured = probe.snapshot().expect("resource snapshot with missing template identifier");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    fs::write(template.join("machine-id"), b"cached identity")
        .expect("restore template identifier");
    fs::set_permissions(template.join("machine-id"), fs::Permissions::from_mode(0o600))
        .expect("template identifier mode");
    fs::remove_file(template.join("state.vzvmsave")).expect("remove template state");
    let measured = probe.snapshot().expect("resource snapshot with incomplete template");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    fs::remove_dir_all(&template).expect("remove incomplete template");
    let measured = probe.snapshot().expect("resource snapshot with orphan stable share");
    assert!(measured.scratch_dirs.iter().any(|path| path == "0/scratch/vm-snapshots"));
    assert!(measured.scratch_dirs.iter().any(|path| {
        path.ends_with(&format!("vm-snapshots/{}.share", "a".repeat(TEMPLATE_KEY_LENGTH)))
    }));
    fs::remove_dir(&stable_share).expect("remove orphan stable share");
    let measured = probe.snapshot().expect("resource snapshot with lock only");
    assert_clean_cache(&measured);
    fs::remove_file(&lock).expect("remove snapshot lock");
    let measured = probe.snapshot().expect("resource snapshot with empty cache");
    assert_clean_cache(&measured);
}

#[tokio::test]
async fn timed_out_guest_task_keeps_traffic_fenced_until_reader_exits() {
    let fixture = Fixture::new(None);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("session");
    *fixture.doorbell_reply.lock().expect("reply") =
        DOORBELL_REPLY[..GUEST_ACK_FRAME_BYTES].to_vec();
    fixture.blocked_guest_read.store(true, Ordering::Release);
    let result =
        session.run_guest_task(&contained_task_with_runtime(Duration::from_millis(1))).await;
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        })
    ));
    {
        let requests = fixture.doorbell_requests.lock().expect("requests");
        assert!(requests.len() >= 2);
        assert!(requests.iter().any(|request| request.as_slice() == &b"\0\0\0\x04CAN1"[..]));
    }
    let mut stopped = Box::pin(session.stop(STOP_GRACE));
    assert!(tokio::time::timeout(BLOCKED_GUEST_CHECK, &mut stopped).await.is_err());
    let report = stopped.await.expect("stop after guest reader");
    assert!(report.guest_stopped);
    let log = fixture.log.lock().expect("log");
    assert!(log.len() >= 2);
    assert!(log.iter().filter(|entry| **entry == "backend_stop").count() >= 2);
}

#[tokio::test]
async fn failed_cancellation_send_keeps_guest_task_timeout_primary() {
    let fixture = Fixture::new(None);
    *fixture.doorbell_reply.lock().expect("reply") =
        DOORBELL_REPLY[..GUEST_ACK_FRAME_BYTES].to_vec();
    fixture.blocked_guest_read.store(true, Ordering::Release);
    fixture.fail_cancel_write.store(true, Ordering::Release);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("session");
    let error = session
        .run_guest_task(&contained_task_with_runtime(Duration::from_millis(1)))
        .await
        .expect_err("deadline must fail");
    assert!(matches!(
        error.root_cause(),
        Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestTaskTimedOut,
        }
    ));
    // see NGG-1743
    assert!(matches!(
        error.cleanup(),
        Some(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

#[tokio::test]
async fn measured_cycle_rejects_public_session_residue() {
    use measurement_harness::{
        MeasurementClock, MeasurementError, MicroVmCycle, MonotonicClock, SessionCycle,
    };

    let fixture = Fixture::new_with_stream(None, 0);
    fixture.stop_fails.store(true, Ordering::Release);
    let clock: Arc<dyn MeasurementClock> = Arc::new(MonotonicClock);
    let mut cycle = MicroVmCycle::new(
        fixture.spec,
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
        clock,
    );
    let result = cycle.run().await;
    assert!(matches!(result, Err(MeasurementError::Residue(items)) if !items.is_empty()));
}

const LIVE_RUN_CREATED_AT_MS: i64 = 1;
const LIVE_ACCEPTANCE_RUN_GROUP: &str = "live-acceptance";

fn live_agent_run_record(run_id: AgentRunId, run_label: &str, root: &Path) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(run_label.to_owned()).expect("run group"),
            repository_id: root.to_string_lossy().into_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: LIVE_RUN_CREATED_AT_MS,
            updated_at_ms: LIVE_RUN_CREATED_AT_MS,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: run_label.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

async fn live_store(
    root: &Path,
    run_id: AgentRunId,
    run_label: &str,
) -> Result<Arc<store::SqlStore>> {
    let sql = Arc::new(store::open_app_sql_store(root)?);
    sql.insert_agent_run(live_agent_run_record(run_id, run_label, root)).await?;
    Ok(sql)
}

#[tokio::test]
async fn live_store_fixture_inserts_parent_before_microvm_session() {
    let root = tempfile::tempdir().expect("live fixture root");
    let run_id = AgentRunId::generate().expect("run id");
    let sql =
        live_store(root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP).await.expect("fixture store");
    let session = SessionDescription::new(
        run_id,
        IsolationClass::MicroVm,
        GuestArchitecture::X86_64,
        MANIFEST_DIGEST.to_owned(),
    )
    .expect("session");
    sql.record_microvm_preparing(NewMicroVmRecord {
        session: session.clone(),
        run_fence: FENCE,
        sidecar_digest: None,
        process_identity: "fixture-vm".to_owned(),
        scratch_path: root.path().join("scratch").to_string_lossy().into_owned(),
        worktree_identity: "fixture-worktree".to_owned(),
        user_layer: None,
    })
    .await
    .expect("session insert");
    let stored = sql.get_microvm_record_for_run(run_id).await.expect("session lookup");
    assert_eq!(stored.expect("session row").session.session_id, session.session_id);
}

const LIVE_CYCLES: usize = measurement_harness::DEFAULT_LIVE_CYCLES;

fn benchmark_scratch_root(
    shared: &Mutex<Option<ScratchRoot>>,
    candidate: &ScratchRoot,
) -> ScratchRoot {
    shared
        .lock()
        .expect("shared benchmark scratch")
        .get_or_insert_with(|| candidate.clone())
        .clone()
}

#[test]
fn benchmark_cycles_keep_first_scratch_root_for_template_reuse() {
    assert_eq!(LIVE_CYCLES, 20);
    let first = tempfile::tempdir().expect("first scratch root");
    let second = tempfile::tempdir().expect("second scratch root");
    fs::set_permissions(first.path(), fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private first scratch root");
    fs::set_permissions(second.path(), fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private second scratch root");
    let first_root = ScratchRoot::new(first.path().canonicalize().expect("first canonical root"))
        .expect("first scratch");
    let second_root =
        ScratchRoot::new(second.path().canonicalize().expect("second canonical root"))
            .expect("second scratch");
    let session_id =
        MicroVmSessionId::try_from("a".repeat(SESSION_ID_HEX_BYTES)).expect("session id");
    let shared = Mutex::new(None);
    let selected_first = benchmark_scratch_root(&shared, &first_root);
    let selected_second = benchmark_scratch_root(&shared, &second_root);
    assert_ne!(
        ScratchLayer::planned_path(&first_root, &session_id),
        ScratchLayer::planned_path(&second_root, &session_id)
    );
    assert_eq!(
        ScratchLayer::planned_path(&selected_first, &session_id),
        ScratchLayer::planned_path(&selected_second, &session_id)
    );
}

#[tokio::test]
#[ignore]
async fn live_microvm_subscription_reaches_ready() {
    use measurement_harness::{
        ArtifactDigests, ArtifactSizes, MeasurementClock, MeasurementResult, MeasurementSpec,
        MicroVmCycle, MonotonicClock, NativeHostProbe, NativeResourceProbe, SessionCycle,
        measure_microvm,
    };
    const LIVE_SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
    const RECORD_DIRECTORY: &str = "tools/benchmarks/microvm/records";

    fn required(name: &str) -> String {
        std::env::var(name).expect("required live benchmark setting")
    }

    fn digest(name: &str) -> [u8; DIGEST_BYTES] {
        let value = required(name);
        assert_eq!(value.len(), DIGEST_BYTES * 2);
        std::array::from_fn(|index| {
            u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).expect("digest byte")
        })
    }

    fn directory_bytes(root: &Path) -> u64 {
        let mut total = 0_u64;
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory).expect("sidecar directory") {
                let entry = entry.expect("sidecar entry");
                let metadata = entry.path().symlink_metadata().expect("sidecar metadata");
                assert!(!metadata.file_type().is_symlink());
                if metadata.is_dir() {
                    pending.push(entry.path());
                } else if metadata.is_file() {
                    total = total.checked_add(metadata.len()).expect("sidecar size");
                }
            }
        }
        total
    }

    let run_label = required("NGG_MICROVM_BENCH_RUN");
    assert!(!run_label.is_empty());
    assert!(run_label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'));
    let manifest = PathBuf::from(required("NGG_MICROVM_BENCH_MANIFEST"));
    let kernel = PathBuf::from(required("NGG_MICROVM_BENCH_KERNEL"));
    let rootfs = PathBuf::from(required("NGG_MICROVM_BENCH_ROOTFS"));
    let kernel_digest = digest("NGG_MICROVM_BENCH_KERNEL_SHA256");
    let rootfs_digest = digest("NGG_MICROVM_BENCH_ROOTFS_SHA256");
    let manifest_digest = required("NGG_MICROVM_BENCH_MANIFEST_SHA256");
    let (manifest_bytes, kernel_bytes, rootfs_bytes) = pinned_guest_sizes(&manifest);
    let sidecar = if cfg!(target_os = "linux") {
        Some((
            PathBuf::from(required("NGG_MICROVM_BENCH_SIDECAR_DIR")),
            required("NGG_MICROVM_BENCH_SIDECAR_SHA256"),
        ))
    } else {
        None
    };
    let digests = ArtifactDigests {
        manifest_sha256: manifest_digest.clone(),
        kernel_sha256: required("NGG_MICROVM_BENCH_KERNEL_SHA256"),
        rootfs_sha256: required("NGG_MICROVM_BENCH_ROOTFS_SHA256"),
        sidecar_sha256: sidecar.as_ref().map(|(_, value)| value.clone()),
        sizes: ArtifactSizes {
            manifest_bytes,
            kernel_bytes,
            rootfs_bytes,
            sidecar_bytes: sidecar.as_ref().map(|(path, _)| directory_bytes(path)),
        },
    };
    let keep_dir = std::env::var_os("NGG_MICROVM_BENCH_KEEP_DIR").map(|base| {
        let base = PathBuf::from(base);
        assert!(base.is_absolute(), "benchmark keep directory must be absolute");
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("benchmark keep directory timestamp")
            .as_nanos();
        let directory = base.join(format!("run-{started}"));
        fs::create_dir_all(&directory).expect("benchmark keep directory");
        directory
    });
    let roots = Mutex::new(Vec::<TempDir>::new());
    let shared_scratch = Mutex::new(None);
    let consoles: Vec<_> =
        (0..LIVE_CYCLES).map(|_| Arc::new(Mutex::new(None::<Vec<u8>>))).collect();
    let resource_roots = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let resource_probe = Arc::new(NativeResourceProbe { roots: Arc::clone(&resource_roots) });
    let factory = |cycle: usize,
                   clock: Arc<dyn MeasurementClock>|
     -> MeasurementResult<Box<dyn SessionCycle>> {
        let fixture = Fixture::new_on_live_scratch();
        let scratch_root = benchmark_scratch_root(&shared_scratch, &fixture.scratch_root);
        let root = fixture._root;
        let root_path = root.path().to_path_buf();
        roots.lock().expect("fixture roots").push(root);
        let runtime = root_path.join("runtime");
        std::os::unix::fs::DirBuilderExt::mode(&mut fs::DirBuilder::new(), PRIVATE_RUNTIME_MODE)
            .create(&runtime)
            .expect("runtime directory");
        let artifacts = SessionArtifacts::new(
            SessionArtifactFiles {
                manifest: manifest.clone(),
                manifest_bytes,
                kernel: kernel.clone(),
                kernel_sha256: kernel_digest,
                kernel_bytes,
                base_disk: rootfs.clone(),
                base_disk_sha256: rootfs_digest,
                base_disk_bytes: rootfs_bytes,
            },
            sidecar.clone(),
            runtime,
        )?;
        let architecture = if cfg!(target_arch = "aarch64") {
            GuestArchitecture::Aarch64
        } else {
            GuestArchitecture::X86_64
        };
        let run_id = AgentRunId::generate()?;
        let description = SessionDescription::new(
            run_id,
            IsolationClass::MicroVm,
            architecture,
            manifest_digest.clone(),
        )?;
        let limits =
            ResourceLimits::new(VCPUS, MEMORY_BYTES, LIVE_SCRATCH_BYTES, OUTPUT_BYTES, RUNTIME)?;
        let spec = SessionSpec::new(
            description,
            RepositoryLeaseFence::new(FENCE).expect("measurement fence"),
            fixture.worktree,
            root_path.join("checkout"),
            artifacts,
            SessionCapacity::new(scratch_root, limits),
            REVISION,
        )?;
        let handle = tokio::runtime::Handle::current();
        let insert_root = root_path.clone();
        let insert_label = run_label.clone();
        let sql = std::thread::spawn(move || {
            handle.block_on(live_store(&insert_root, run_id, &insert_label))
        })
        .join()
        .map_err(|_| measurement_harness::MeasurementError::Invalid("agent run insert thread"))??;
        resource_roots.lock().expect("resource roots").push(root_path);
        let probe: Arc<dyn measurement_harness::ResourceProbe> = resource_probe.clone();
        Ok(Box::new(
            MicroVmCycle::new(
                spec,
                Arc::new(agents::microvm::session::NativeSessionBackend),
                Arc::new(agents::microvm::session::SqlSessionRecords::new(sql)),
                fixture.gateway_service,
                Arc::new(agents::microvm::session::NativeGuestTransport::new()),
                Arc::new(agents::microvm::session::SystemSessionClock),
                clock,
            )
            .with_resource_probe(probe)?
            .with_console_capture(Arc::clone(&consoles[cycle])),
        ))
    };
    let measurement = measure_microvm(MeasurementSpec {
        cycles: LIVE_CYCLES,
        host: &NativeHostProbe,
        clock: Arc::new(MonotonicClock),
        digests,
        resource_probe: Some(resource_probe.as_ref()),
        cycle_factory: &factory,
    })
    .await;
    if let Some(directory) = &keep_dir {
        for (cycle, root) in roots.lock().expect("fixture roots").iter().enumerate() {
            let destination = directory.join(format!("fixture-{cycle}"));
            assert!(!destination.exists(), "benchmark fixture destination already exists");
            assert!(
                Command::new("cp")
                    .arg("-R")
                    .arg(root.path())
                    .arg(&destination)
                    .status()
                    .expect("copy benchmark fixture")
                    .success(),
                "copy benchmark fixture failed"
            );
        }
        for (cycle, console) in consoles.iter().enumerate() {
            if let Some(bytes) = console.lock().expect("guest console").as_ref() {
                fs::write(directory.join(format!("console-{cycle}.log")), bytes)
                    .expect("write guest console");
            }
        }
    }
    let record = match measurement {
        Ok(record) => record,
        Err(error) => {
            if let Some(failure) = measurement_harness::failed_measurement_record(&error) {
                fs::create_dir_all(RECORD_DIRECTORY).expect("record directory");
                let destination =
                    Path::new(RECORD_DIRECTORY).join(format!("{run_label}.failure.json"));
                fs::write(
                    destination,
                    serde_json::to_vec_pretty(&failure).expect("serialize failure record"),
                )
                .expect("record failed measurement");
            }
            panic!("live measurement: {error}")
        }
    };
    #[cfg(target_os = "macos")]
    if let Err(error) = measurement_harness::require_warm_restores(&record, LIVE_CYCLES) {
        fs::create_dir_all(RECORD_DIRECTORY).expect("record directory");
        let destination = Path::new(RECORD_DIRECTORY).join(format!("{run_label}.failure.json"));
        let failure = measurement_harness::rejected_measurement_record(&record, &error);
        fs::write(
            destination,
            serde_json::to_vec_pretty(&failure).expect("serialize rejected measurement"),
        )
        .expect("record rejected measurement");
        panic!("live measurement: {error}")
    }
    fs::create_dir_all(RECORD_DIRECTORY).expect("record directory");
    let destination = Path::new(RECORD_DIRECTORY).join(format!("{run_label}.json"));
    let json = serde_json::to_vec_pretty(&record).expect("serialize record");
    fs::write(destination, json).expect("record measurement");
}

const LIVE_GUEST_SCRIPT: &str = include_str!("../../../../tools/benchmarks/microvm/guest_io.py");
const LIVE_SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
const LIVE_MEMORY_STEP_BYTES: u64 = 16 * 1024 * 1024;
const LIVE_MEMORY_OVERHEAD_ALLOWANCE_BYTES: u64 = 64 * 1024 * 1024;
const LIVE_MEMORY_MIN_RESERVE_BYTES: u64 = 128 * 1024 * 1024;
const LIVE_MEMORY_RESERVE_DIVISOR: u64 = 4;
const LIVE_STDOUT_BYTES: usize = 512 * 1024;
const LIVE_STDOUT_SEED: u8 = b'Z';
const LIVE_READER_DELAY: Duration = Duration::from_millis(400);
const LIVE_TASK_RUNTIME: Duration = Duration::from_secs(30);
const LIVE_PYTHON_COMMAND_OPTION: &str = "-c";
const LIVE_MEMORY_LIMIT_MODE: &str = "--memory-limit";
const LIVE_MEMORY_MODE: &str = "--memory";
const LIVE_STDOUT_MODE: &str = "--stdout";
const LIVE_MANIFEST_MODE: &str = "--manifest";
const LIVE_TRUE_PROGRAM: &str = "/bin/true";
const LIVE_PROFILE_SCAN_BYTES: usize = 64 * 1024;

fn live_artifact_contains_bytes(path: &Path, needle: &[u8]) -> bool {
    assert!(!needle.is_empty());
    let mut file = fs::File::open(path).expect("guest artifact");
    let mut buffer = [0_u8; LIVE_PROFILE_SCAN_BYTES];
    let mut overlap = Vec::with_capacity(LIVE_PROFILE_SCAN_BYTES + needle.len());
    loop {
        let count = file.read(&mut buffer).expect("guest artifact bytes");
        if count == 0 {
            return false;
        }
        overlap.extend_from_slice(&buffer[..count]);
        if overlap.windows(needle.len()).any(|part| part == needle) {
            return true;
        }
        let retained = needle.len() - 1;
        if overlap.len() > retained {
            let discard = overlap.len() - retained;
            overlap.drain(..discard);
        }
    }
}

#[test]
fn live_profile_artifact_scan_detects_split_dummy_value() {
    let root = tempfile::tempdir().expect("artifact fixture");
    let path = root.path().join("scratch.raw");
    let dummy = b"generated-test-only-value";
    let mut bytes = vec![b'x'; LIVE_PROFILE_SCAN_BYTES - 3];
    bytes.extend_from_slice(dummy);
    fs::write(&path, bytes).expect("artifact bytes");
    assert!(live_artifact_contains_bytes(&path, dummy));
    assert!(!live_artifact_contains_bytes(&path, b"different-test-only-value"));
}

struct DelayedNativeBackend {
    armed: Arc<AtomicBool>,
    delayed: Arc<AtomicBool>,
    console: Arc<Mutex<Option<Vec<u8>>>>,
    launch_started: Arc<Mutex<Option<Instant>>>,
}

impl SessionBackend for DelayedNativeBackend {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()> {
        NativeSessionBackend.verify_artifacts(spec)
    }

    fn verify_host(&self, spec: &SessionSpec) -> Result<()> {
        NativeSessionBackend.verify_host(spec)
    }

    fn verify_sandbox(&self, spec: &SessionSpec) -> Result<()> {
        NativeSessionBackend.verify_sandbox(spec)
    }

    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &agents::microvm::share::WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle> {
        *self.launch_started.lock().expect("launch timer") = Some(Instant::now());
        let native = NativeSessionBackend.launch(spec, share, scratch)?;
        let timing = native.start_timing().expect("native start timing");
        Ok(BackendHandle::from_timed_driver(
            Box::new(DelayedNativeDriver {
                native,
                armed: Arc::clone(&self.armed),
                delayed: Arc::clone(&self.delayed),
                console: Arc::clone(&self.console),
            }),
            timing,
        ))
    }

    fn recover(&self, record: &MicroVmRecord, attempt: RunAttempt) -> Result<TeardownReport> {
        NativeSessionBackend.recover(record, attempt)
    }
}

struct DelayedNativeDriver {
    native: BackendHandle,
    armed: Arc<AtomicBool>,
    delayed: Arc<AtomicBool>,
    console: Arc<Mutex<Option<Vec<u8>>>>,
}

impl BackendDriver for DelayedNativeDriver {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.native.console_tail()
    }

    fn stop(&self, grace: Duration) -> Result<GuestExit> {
        let stopped = self.native.stop(grace);
        *self.console.lock().expect("console capture") = self.native.console_tail()?;
        stopped
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(self.native.wait())
    }

    fn probe_liveness(&self) -> Result<bool> {
        self.native.probe_liveness()
    }

    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        let stream = self.native.connect_vsock(port)?;
        if port == agents::microvm::backend::RELAY_PORT && self.armed.swap(false, Ordering::AcqRel)
        {
            Ok(Box::new(DelayedNativeStream {
                inner: stream,
                first_read: true,
                delayed: Arc::clone(&self.delayed),
            }))
        } else {
            Ok(stream)
        }
    }

    fn share_binding(&self) -> ShareBinding {
        self.native.share_binding()
    }

    fn recovery_identity(&self) -> Result<Option<String>> {
        self.native.recovery_identity()
    }

    fn in_process_vm_active(&self) -> Result<bool> {
        self.native.in_process_vm_active()
    }
}

#[test]
fn delayed_native_driver_captures_console_after_stop() {
    struct StoppingConsoleDriver {
        stopped: Arc<AtomicBool>,
    }

    impl BackendDriver for StoppingConsoleDriver {
        fn stop(&self, _grace: Duration) -> Result<GuestExit> {
            self.stopped.store(true, Ordering::Release);
            Ok(GuestExit::Lost)
        }

        fn wait(&self) -> GuestExitFuture<'_> {
            Box::pin(async { Ok(GuestExit::Lost) })
        }

        fn probe_liveness(&self) -> Result<bool> {
            Ok(true)
        }

        fn connect_vsock(&self, _port: u32) -> Result<Box<dyn VmStream>> {
            panic!("unused test connection")
        }

        fn console_tail(&self) -> Result<Option<Vec<u8>>> {
            let bytes = if self.stopped.load(Ordering::Acquire) {
                b"stopped".to_vec()
            } else {
                b"setup failure".to_vec()
            };
            Ok(Some(bytes))
        }
    }

    let console = Arc::new(Mutex::new(None));
    let driver = DelayedNativeDriver {
        native: BackendHandle::from_driver(Box::new(StoppingConsoleDriver {
            stopped: Arc::new(AtomicBool::new(false)),
        })),
        armed: Arc::new(AtomicBool::new(false)),
        delayed: Arc::new(AtomicBool::new(false)),
        console: Arc::clone(&console),
    };
    assert_eq!(driver.console_tail().expect("console tail"), Some(b"setup failure".to_vec()));
    assert_eq!(driver.stop(STOP_GRACE).expect("stop"), GuestExit::Lost);
    assert_eq!(console.lock().expect("console").as_deref(), Some(b"stopped".as_slice()));
}

struct DelayedNativeStream {
    inner: Box<dyn VmStream>,
    first_read: bool,
    delayed: Arc<AtomicBool>,
}

impl Read for DelayedNativeStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.first_read {
            self.first_read = false;
            std::thread::sleep(LIVE_READER_DELAY);
            self.delayed.store(true, Ordering::Release);
        }
        self.inner.read(bytes)
    }
}

impl Write for DelayedNativeStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl VmStream for DelayedNativeStream {
    fn shutdown_stream(&self) -> std::io::Result<()> {
        self.inner.shutdown_stream()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        self.inner.try_clone_stream()
    }
}

fn live_required(name: &str) -> String {
    std::env::var(name).expect("required native microVM artifact")
}

fn live_digest(name: &str) -> [u8; DIGEST_BYTES] {
    let value = live_required(name);
    assert_eq!(value.len(), DIGEST_BYTES * 2);
    std::array::from_fn(|index| {
        u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).expect("artifact digest byte")
    })
}

fn pinned_guest_sizes(path: &Path) -> (u64, u64, u64) {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .expect("guest manifest")
        .take(shared_types::guest_manifest::MAX_GUEST_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .expect("guest manifest bytes");
    let manifest =
        shared_types::guest_manifest::decode_guest_manifest(&bytes).expect("guest manifest schema");
    (bytes.len() as u64, manifest.kernel_bytes(), manifest.rootfs_shipped_bytes())
}

#[tokio::test]
async fn persisted_parent_precedes_sql_session_start() {
    let fixture = Fixture::new(None);
    let run_id = fixture.spec.description().run_id;
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("session store");
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::new(agents::microvm::session::SqlSessionRecords::new(Arc::clone(&sql))),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let (session, _events) =
        MicroVmSession::start(fixture.spec, services).await.expect("session with persisted parent");
    let records = sql.list_unsettled_microvms().await.expect("recorded session");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].session.run_id, run_id);
    let report = session.stop(STOP_GRACE).await.expect("session stop");
    assert!(report.guest_stopped);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_sql_start_reaches_launch_and_cleans_pre_gateway_failure() {
    let fixture = Fixture::new(Some(Failure::Launch));
    let run_id = fixture.spec.description().run_id;
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("session store");
    let services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::new(agents::microvm::session::SqlSessionRecords::new(Arc::clone(&sql))),
        Arc::new(gitvane_core::agent_run_egress::ProviderSessionGateway::new()),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let result = MicroVmSession::start(fixture.spec, services).await;
    assert!(matches!(result, Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. })));
    {
        let log = fixture.log.lock().expect("log");
        assert!(log.contains(&"launch"));
        assert!(!log.contains(&"issue"));
        assert!(!log.contains(&"revoke"));
    }
    let records = sql.list_unsettled_microvms().await.expect("recorded session");
    assert_eq!(records.len(), 0);
    let record = sql.get_microvm_record_for_run(run_id).await.expect("session lookup");
    let record = record.expect("stopped session");
    assert_eq!(record.session.state, MicroVmState::Stopped);
    assert!(!Path::new(&record.scratch_path).exists());
}

async fn start_live_acceptance_session(
    selected_profile: Option<SelectedCliProfile>,
) -> (
    TempDir,
    MicroVmSession,
    tokio::sync::mpsc::Receiver<SessionEvent>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<Mutex<Option<Vec<u8>>>>,
    PathBuf,
    Arc<store::SqlStore>,
) {
    let Fixture { _root: root, worktree, scratch_root, gateway_service, .. } =
        Fixture::new_on_live_scratch();
    let artifacts = live_session_artifacts(&root.path().join("runtime"));
    let architecture = if cfg!(target_arch = "aarch64") {
        GuestArchitecture::Aarch64
    } else {
        GuestArchitecture::X86_64
    };
    let run_id = AgentRunId::generate().expect("run id");
    let description = SessionDescription::new(
        run_id,
        IsolationClass::MicroVm,
        architecture,
        live_required("NGG_MICROVM_BENCH_MANIFEST_SHA256"),
    )
    .expect("live description");
    let limits = ResourceLimits::new(
        VCPUS,
        MEMORY_BYTES,
        LIVE_SCRATCH_BYTES,
        agents::microvm::task_protocol::MAX_OUTPUT_BYTES as u64,
        RUNTIME,
    )
    .expect("live limits");
    let worktree_path = worktree.canonical_path.clone();
    let spec = SessionSpec::new(
        description,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        worktree,
        root.path().join("checkout"),
        artifacts,
        SessionCapacity::new(scratch_root, limits),
        REVISION,
    )
    .expect("live spec");
    let spec = match selected_profile {
        Some(profile) => spec.with_selected_cli_profile(profile),
        None => spec,
    };
    let sql = live_store(root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP).await.expect("live store");
    let armed = Arc::new(AtomicBool::new(false));
    let delayed = Arc::new(AtomicBool::new(false));
    let console = Arc::new(Mutex::new(None));
    let launch_started = Arc::new(Mutex::new(None::<Instant>));
    let services = SessionServices::new(
        Arc::new(DelayedNativeBackend {
            armed: Arc::clone(&armed),
            delayed: Arc::clone(&delayed),
            console: Arc::clone(&console),
            launch_started: Arc::clone(&launch_started),
        }),
        Arc::new(agents::microvm::session::SqlSessionRecords::new(Arc::clone(&sql))),
        gateway_service,
        Arc::new(agents::microvm::session::NativeGuestTransport::new()),
        Arc::new(agents::microvm::session::SystemSessionClock),
    );
    let (session, events) = MicroVmSession::start(spec, services).await.expect("live session");
    eprintln!("GITVANE_START_KIND={:?}", session.vm_start_timing().expect("start kind").kind);
    let launch_to_ready =
        launch_started.lock().expect("launch timer").expect("native launch").elapsed();
    eprintln!("GITVANE_LAUNCH_TO_READY_NS={}", launch_to_ready.as_nanos());
    (root, session, events, armed, delayed, console, worktree_path, sql)
}

fn live_acceptance_task(program: &str, arguments: &[&str]) -> GuestTask {
    let profile = WorkerProcessProfile::new(
        PathBuf::from(program),
        arguments.iter().map(|value| (*value).into()).collect(),
        Vec::new(),
    )
    .expect("live task profile");
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: LIVE_TASK_RUNTIME,
            termination_grace: STOP_GRACE,
            drain_deadline: LIVE_TASK_RUNTIME,
            output_updates: agents::MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .expect("live task")
}

#[tokio::test]
#[ignore]
async fn live_guest_reads_embedded_manifest_from_base_image() {
    let (_root, session, _events, _armed, _delayed, console, _worktree, _sql) =
        start_live_acceptance_session(None).await;
    let start_kind = session.vm_start_timing().expect("start kind").kind;
    let task = live_acceptance_task(
        MEASURED_IO_PROGRAM,
        &[LIVE_PYTHON_COMMAND_OPTION, LIVE_GUEST_SCRIPT, LIVE_MANIFEST_MODE],
    );
    let result = session.run_guest_task(&task).await;
    let stopped = session.stop(STOP_GRACE).await;
    let console = match console.lock() {
        Ok(console) => console,
        Err(error) => panic!("guest console lock: {error}"),
    };
    let Some(console) = console.as_deref() else {
        panic!("guest console tail unavailable");
    };
    let report = match stopped {
        Ok(report) => report,
        Err(error) => {
            panic!("live teardown: {error}; console: {}", String::from_utf8_lossy(console))
        }
    };
    assert!(
        report.guest_stopped,
        "guest did not stop; console: {}",
        String::from_utf8_lossy(console)
    );
    #[cfg(target_os = "linux")]
    assert_eq!(
        start_kind,
        agents::microvm::backend::VmStartKind::Restore,
        "session cold booted; console: {}",
        String::from_utf8_lossy(console)
    );
    #[cfg(target_os = "macos")]
    assert!(
        matches!(
            start_kind,
            agents::microvm::backend::VmStartKind::ColdBoot
                | agents::microvm::backend::VmStartKind::Restore
        ),
        "session fell back; console: {}",
        String::from_utf8_lossy(console)
    );
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            panic!("guest manifest read: {error}; console: {}", String::from_utf8_lossy(console))
        }
    };
    assert_eq!(result.exit_code, 0);
    let actual: serde_json::Value =
        serde_json::from_slice(&result.stdout).expect("in-guest manifest json");
    let mut expected: serde_json::Value = serde_json::from_slice(
        &fs::read(live_required("NGG_MICROVM_BENCH_MANIFEST")).expect("host manifest bytes"),
    )
    .expect("host manifest json");
    let fields = expected.as_object_mut().expect("host manifest object");
    for field in ["rootfsSha256", "rootfsUncompressedBytes", "rootfsShippedBytes"] {
        assert!(fields.remove(field).is_some());
    }
    assert_eq!(actual, expected);
    let packages = actual["packages"].as_array().expect("base package population");
    assert!(!packages.is_empty());
}

#[tokio::test]
#[ignore = "NGG-70 live acceptance requires a real VM and rebuilt guest image"]
async fn live_guest_delivers_inbox_doorbell_during_running_task() {
    const READY_FILE: &str = "doorbell-ready";
    const RELEASE_FILE: &str = "doorbell-release";
    const RECEIVED_FILE: &str = "doorbell-received";
    const TASK_OUTPUT: &str = "task output";
    const TASK_SCRIPT: &str = concat!(
        "from pathlib import Path\nimport socket\nimport time\n",
        "listener = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)\n",
        "listener.bind('\\0gitvane-inbox-doorbell')\nlistener.settimeout(20)\n",
        "Path('doorbell-ready').write_text('ready')\n",
        "print('task output', end='', flush=True)\n",
        "Path('doorbell-received').write_text(str(int.from_bytes(listener.recv(8), 'big')))\n",
        "deadline = time.monotonic() + 20\n",
        "while not Path('doorbell-release').exists():\n",
        "    if time.monotonic() >= deadline:\n",
        "        raise TimeoutError('release missing')\n",
        "    time.sleep(0.02)"
    );
    let (_root, session, _events, _armed, _delayed, _console, worktree, _sql) =
        start_live_acceptance_session(None).await;
    let session = Arc::new(session);
    let run_id = session.description().run_id;
    let task_session = Arc::clone(&session);
    let running = tokio::spawn(async move {
        task_session
            .run_guest_task(&live_acceptance_task(
                MEASURED_IO_PROGRAM,
                &[LIVE_PYTHON_COMMAND_OPTION, TASK_SCRIPT],
            ))
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !worktree.join(READY_FILE).exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("running guest task ready");
    assert!(!running.is_finished());
    session
        .send_inbox_doorbell(run_id, RepositoryLeaseFence::new(FENCE).expect("fence"), REVISION)
        .await
        .expect("doorbell during task");
    assert!(!running.is_finished());
    tokio::time::timeout(Duration::from_secs(10), async {
        while !worktree.join(RECEIVED_FILE).exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("guest doorbell receiver");
    assert_eq!(
        fs::read_to_string(worktree.join(RECEIVED_FILE)).expect("received revision"),
        REVISION.to_string()
    );
    fs::write(worktree.join(RELEASE_FILE), b"release").expect("release task");
    let result = running.await.expect("task join").expect("guest task");
    assert_eq!(result.stdout, TASK_OUTPUT.as_bytes());
    assert_eq!(result.exit_code, 0);
    let report = session.stop(STOP_GRACE).await.expect("live teardown");
    assert!(report.guest_stopped);
}

#[tokio::test]
#[ignore = "NGG-70 live acceptance requires a real VM and rebuilt guest image"]
async fn live_guest_agent_reads_file_written_by_setup_overlay() {
    const STAGE_NAME: &str = ".gitvane-setup-overlay";
    const OUTPUT_FILE: &str = "installed.txt";
    const OUTPUT_CONTENT: &str = "setup dependency";
    const AGENT_EDIT: &str = "agent-edit.txt";
    const SETUP_SCRIPT: &str =
        "from pathlib import Path; Path('installed.txt').write_text('setup dependency')";
    const AGENT_SCRIPT: &str = "from pathlib import Path; print(Path('/worktree/installed.txt').read_text(), end=''); Path('agent-edit.txt').write_text('agent edit')";
    let (_root, session, _events, _armed, _delayed, console, worktree, _sql) =
        start_live_acceptance_session(None).await;
    fs::create_dir(worktree.join(STAGE_NAME)).expect("staged setup directory");
    let setup_profile = WorkerProcessProfile::new(
        PathBuf::from(MEASURED_IO_PROGRAM),
        vec![LIVE_PYTHON_COMMAND_OPTION.into(), SETUP_SCRIPT.into()],
        vec![("GITVANE_SETUP_STAGE".into(), STAGE_NAME.into())],
    )
    .expect("setup profile");
    let setup = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(setup_profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: LIVE_TASK_RUNTIME,
            termination_grace: STOP_GRACE,
            drain_deadline: LIVE_TASK_RUNTIME,
            output_updates: agents::MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .expect("setup task")
    .for_environment_setup();
    let setup_result = session.run_guest_task(&setup).await.expect("setup execution");
    let setup_console = if setup_result.exit_code == 0 {
        Vec::new()
    } else {
        let _stop = session.stop(STOP_GRACE).await;
        console.lock().expect("setup console capture").clone().expect("setup console tail")
    };
    assert_eq!(setup_result.exit_code, 0, "{}", String::from_utf8_lossy(&setup_console));
    assert!(!worktree.join(OUTPUT_FILE).exists());
    let plain = session
        .run_guest_task(&live_acceptance_task("/bin/cat", &[OUTPUT_FILE]))
        .await
        .expect("plain task");
    assert_ne!(plain.exit_code, 0);
    let agent = session
        .run_guest_task(
            &live_acceptance_task(MEASURED_IO_PROGRAM, &[LIVE_PYTHON_COMMAND_OPTION, AGENT_SCRIPT])
                .for_environment_agent(),
        )
        .await
        .expect("agent overlay task");
    let agent_console = if agent.exit_code == 0 {
        Vec::new()
    } else {
        let _stop = session.stop(STOP_GRACE).await;
        console.lock().expect("agent console capture").clone().expect("agent console tail")
    };
    assert_eq!(agent.exit_code, 0, "{}", String::from_utf8_lossy(&agent_console));
    assert_eq!(agent.stdout, OUTPUT_CONTENT.as_bytes());
    session.stop(STOP_GRACE).await.expect("live teardown");
    assert_eq!(fs::read_to_string(worktree.join(AGENT_EDIT)).expect("agent edit"), "agent edit");
    assert!(!worktree.join(OUTPUT_FILE).exists());
}

async fn assert_live_guest_agent_cannot_change_staged_conflict_bundle(environment_overlay: bool) {
    const BUNDLE_CONTENT: &str = "verified bundle";
    const BUNDLE_MODE: u32 = 0o444;
    const SETUP_STAGE: &str = ".gitvane-setup-conflict-bundle";
    const SETUP_STAGE_ENVIRONMENT: &str = "GITVANE_SETUP_STAGE";
    const SHADOW_CONTENT: &str = "shadow bundle";
    const AGENT_EDIT: &str = "agent-edit.txt";
    const BUNDLE_NONCE: &str = "ab";
    const BUNDLE_NONCE_REPEAT: usize = 32;
    const BUNDLE_SUFFIX: &str = ".json";
    let staged_name = format!(
        "{STAGED_CONFLICT_BUNDLE_FILE_PREFIX}{}{BUNDLE_SUFFIX}",
        BUNDLE_NONCE.repeat(BUNDLE_NONCE_REPEAT)
    );
    let guest_bundle_path = format!("{SHARE_MOUNT_POINT}/{staged_name}");
    let agent_script = format!("from pathlib import Path; Path('{AGENT_EDIT}').write_text('run')");
    let (_root, session, _events, _armed, _delayed, _console, worktree, _sql) =
        start_live_acceptance_session(None).await;
    fs::create_dir(worktree.join(SETUP_STAGE)).expect("setup stage");
    let setup_script =
        format!("from pathlib import Path; Path('{staged_name}').write_text('{SHADOW_CONTENT}')");
    let setup_profile = WorkerProcessProfile::new(
        PathBuf::from(MEASURED_IO_PROGRAM),
        vec![LIVE_PYTHON_COMMAND_OPTION.into(), setup_script.into()],
        vec![(SETUP_STAGE_ENVIRONMENT.into(), SETUP_STAGE.into())],
    )
    .expect("setup profile");
    let setup = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(setup_profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: LIVE_TASK_RUNTIME,
            termination_grace: STOP_GRACE,
            drain_deadline: LIVE_TASK_RUNTIME,
            output_updates: agents::MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .expect("setup task")
    .for_environment_setup();
    let setup_result = session.run_guest_task(&setup).await.expect("setup execution");
    assert_eq!(setup_result.exit_code, 0);
    let staged = worktree.join(&staged_name);
    fs::write(&staged, BUNDLE_CONTENT).expect("staged bundle");
    fs::set_permissions(&staged, fs::Permissions::from_mode(BUNDLE_MODE))
        .expect("staged bundle mode");
    let agent_profile = WorkerProcessProfile::new(
        PathBuf::from(MEASURED_IO_PROGRAM),
        vec![LIVE_PYTHON_COMMAND_OPTION.into(), agent_script.into()],
        vec![(STAGED_CONFLICT_BUNDLE_PATH_ENV.into(), guest_bundle_path.into())],
    )
    .expect("agent profile");
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(agent_profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: LIVE_TASK_RUNTIME,
            termination_grace: STOP_GRACE,
            drain_deadline: LIVE_TASK_RUNTIME,
            output_updates: agents::MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .expect("agent task");
    let task =
        if environment_overlay { task.for_environment_agent() } else { task.for_agent_git() };
    assert!(matches!(
        session.run_guest_task(&task).await,
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable })
    ));
    assert_eq!(fs::read_to_string(&staged).expect("staged bundle"), BUNDLE_CONTENT);
    assert_eq!(
        fs::metadata(&staged).expect("staged metadata").permissions().mode() & 0o777,
        BUNDLE_MODE
    );
    session.stop(STOP_GRACE).await.expect("live teardown");
    assert!(!worktree.join(AGENT_EDIT).exists());
}

#[tokio::test]
#[ignore = "NGG-2106 live acceptance requires a rebuilt guest image"]
async fn live_guest_agent_with_environment_overlay_cannot_change_staged_conflict_bundle() {
    assert_live_guest_agent_cannot_change_staged_conflict_bundle(true).await;
}

#[tokio::test]
#[ignore = "NGG-2106 live acceptance requires a rebuilt guest image"]
async fn live_guest_agent_with_git_overlay_cannot_change_staged_conflict_bundle() {
    assert_live_guest_agent_cannot_change_staged_conflict_bundle(false).await;
}

const BUNDLE_MEMORY_SCRIPT: &str =
    include_str!("../../../../tools/ci/tests/guest_bundle_memory.py");
const BUNDLE_MEMORY_SCRIPT_NAME: &str = "bundle-memory-probe.py";
const BUNDLE_MEMORY_SCRIPT_PATH: &str = "/worktree/bundle-memory-probe.py";
const BUNDLE_MEMORY_MIB: usize = 1024 * 1024;
const BUNDLE_MEMORY_PAYLOADS: [usize; 3] =
    [BUNDLE_MEMORY_MIB, 25 * BUNDLE_MEMORY_MIB, 49 * BUNDLE_MEMORY_MIB];
const BUNDLE_MEMORY_LIMIT: u64 = 32 * BUNDLE_MEMORY_MIB as u64;
const BUNDLE_MEMORY_GROWTH_ALLOWANCE: u64 = 8 * BUNDLE_MEMORY_MIB as u64;
const BUNDLE_MEMORY_STREAM: &str = "stream";
const BUNDLE_MEMORY_ANON: &str = "retain-anon";
const BUNDLE_MEMORY_MEMFD: &str = "retain-memfd";

#[derive(Debug, serde::Deserialize)]
struct BundleMemorySnapshot {
    peak_bytes: u64,
    current_bytes: u64,
    anon: u64,
    file: u64,
    shmem: u64,
}

#[derive(Debug, serde::Deserialize)]
struct BundleMemoryProbe {
    mode: String,
    bytes: usize,
    sha256: String,
    verification: BundleMemorySnapshot,
    completed: BundleMemorySnapshot,
    retained_anon_bytes: usize,
    retained_file_bytes: usize,
}

fn bundle_memory_is_bounded(probe: &BundleMemoryProbe) -> bool {
    probe.completed.peak_bytes <= BUNDLE_MEMORY_LIMIT
}

async fn live_bundle_memory_probe(
    payload_bytes: usize,
    mode: &str,
) -> std::result::Result<BundleMemoryProbe, Box<dyn std::error::Error>> {
    let (_root, session, _events, _armed, _delayed, _console, worktree, _sql) =
        start_live_acceptance_session(None).await;
    let measured = async {
        fs::write(worktree.join(BUNDLE_MEMORY_SCRIPT_NAME), BUNDLE_MEMORY_SCRIPT)?;
        let installation =
            live_acceptance_task(MEASURED_IO_PROGRAM, &[BUNDLE_MEMORY_SCRIPT_PATH, "install"]);
        let installed = session.run_guest_task(&installation).await?;
        if installed.exit_code != 0 {
            return Err(std::io::Error::other(format!(
                "bundle probe installation exited {}: {}",
                installed.exit_code,
                String::from_utf8_lossy(&installed.stderr),
            ))
            .into());
        }
        let bundle = shared_types::ConflictAgentBundle::seal(
            shared_types::ConflictAgentNodeIdentity {
                stack_id: shared_types::StackId::new("stack-2138".to_owned()),
                operation_id: shared_types::StackOperationId::new("memory-2138".to_owned()),
                branch_name: "feature/memory-2138".to_owned(),
            },
            vec![shared_types::ConflictAgentPath {
                path: "bundle-memory.txt".to_owned(),
                stages: shared_types::ConflictAgentStages {
                    ancestor: Some(shared_types::ConflictBlob {
                        oid: "ancestor".to_owned(),
                        mode: 0o100644,
                        content: vec![b'A'; payload_bytes],
                    }),
                    ours: None,
                    theirs: None,
                },
            }],
        )?;
        let descriptor = agents::conflict_delivery::describe_conflict_bundle(&bundle)?;
        let input =
            AgentRunInput::new(BoundedText::new("measure bundle memory".to_owned())?, vec![])?
                .with_conflict_bundle(bundle);
        let stdin = agents::conflict_delivery::guest_stdin_bytes(&input)?;
        let staged = agents::conflict_delivery::launch_descriptor(&input, &stdin)?
            .ok_or_else(|| std::io::Error::other("bundle probe lacks a staged bundle"))?;
        let command = GuestCommandSpec {
            program: "/bin/codex",
            arguments: vec![BUNDLE_MEMORY_SCRIPT_PATH.to_owned(), mode.to_owned()],
            environment: vec![(STAGED_CONFLICT_BUNDLE_PATH_ENV.to_owned(), staged.path)],
            stdin,
            stdin_mode: GuestStdinMode::ClosedAfterPayload,
            input,
            resume_session: None,
        };
        let result = session.run_guest_cli_for_test(&command).await?;
        Ok::<_, Box<dyn std::error::Error>>((descriptor, result))
    }
    .await;
    if measured.is_err()
        && let Ok(Some(console)) = session.console_tail_for_test()
    {
        for line in String::from_utf8_lossy(&console).lines() {
            eprintln!("GUEST_CONSOLE:{line}");
        }
    }
    let stopped = session.stop(STOP_GRACE).await?;
    assert!(stopped.guest_stopped);
    let (descriptor, result) = measured?;
    assert_eq!(result.exit_code, 0, "{}", String::from_utf8_lossy(&result.stderr));
    let probe: BundleMemoryProbe = serde_json::from_slice(&result.stdout)?;
    assert_eq!(probe.mode, mode);
    assert_eq!(probe.bytes, descriptor.bytes);
    assert_eq!(probe.sha256, descriptor.sha256);
    assert!(probe.verification.anon > 0);
    assert!(probe.verification.current_bytes > 0);
    assert!(probe.verification.peak_bytes >= probe.verification.current_bytes);
    assert!(probe.completed.peak_bytes >= probe.verification.peak_bytes);
    assert!(probe.completed.peak_bytes >= probe.completed.current_bytes);
    assert!(probe.completed.file >= probe.completed.shmem);
    eprintln!("GITVANE_BUNDLE_MEMORY={}", String::from_utf8(result.stdout)?);
    Ok(probe)
}

#[tokio::test]
#[ignore = "NGG-2138 requires a rebuilt guest image and native VM"]
async fn live_guest_bundle_verification_has_bounded_memory()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut samples = Vec::new();
    for payload_bytes in BUNDLE_MEMORY_PAYLOADS {
        samples.push(live_bundle_memory_probe(payload_bytes, BUNDLE_MEMORY_STREAM).await?);
    }
    assert!(samples.len() >= 3);
    assert!(samples.iter().all(bundle_memory_is_bounded), "{samples:?}");
    assert!(samples[1].bytes > BUNDLE_MEMORY_LIMIT as usize);
    assert!(samples[2].bytes > samples[1].bytes);
    let mut smallest = u64::MAX;
    let mut largest = 0;
    for sample in &samples {
        assert_eq!(sample.retained_anon_bytes, 0);
        assert_eq!(sample.retained_file_bytes, 0);
        smallest = smallest.min(sample.completed.peak_bytes);
        largest = largest.max(sample.completed.peak_bytes);
    }
    assert!(largest - smallest <= BUNDLE_MEMORY_GROWTH_ALLOWANCE, "{samples:?}");
    Ok(())
}

#[tokio::test]
#[ignore = "NGG-2138 requires a rebuilt guest image and native VM"]
async fn live_guest_bundle_memory_controls_reject_retained_content()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut controls = 0;
    for mode in [BUNDLE_MEMORY_ANON, BUNDLE_MEMORY_MEMFD] {
        let mut samples = Vec::new();
        for payload_bytes in BUNDLE_MEMORY_PAYLOADS.into_iter().skip(1) {
            let probe = live_bundle_memory_probe(payload_bytes, mode).await?;
            assert!(probe.verification.peak_bytes <= BUNDLE_MEMORY_LIMIT, "{probe:?}");
            assert!(!bundle_memory_is_bounded(&probe), "{probe:?}");
            if mode == BUNDLE_MEMORY_ANON {
                assert_eq!(probe.retained_anon_bytes, probe.bytes);
                assert!(probe.completed.anon >= probe.bytes as u64);
            } else {
                assert_eq!(mode, BUNDLE_MEMORY_MEMFD);
                assert_eq!(probe.retained_file_bytes, probe.bytes);
                assert!(probe.completed.shmem >= probe.bytes as u64);
                assert!(probe.completed.file >= probe.bytes as u64);
            }
            samples.push(probe);
            controls += 1;
        }
        assert!(samples.len() >= 2);
        assert!(samples[1].bytes > samples[0].bytes);
        assert!(
            samples[1].completed.peak_bytes
                > samples[0].completed.peak_bytes + BUNDLE_MEMORY_GROWTH_ALLOWANCE,
            "{samples:?}"
        );
    }
    assert!(controls >= 4);
    Ok(())
}

#[tokio::test]
#[ignore]
async fn live_guest_allocation_past_memory_ceiling_is_refused_and_vm_survives() {
    let (_root, session, _events, _armed, _delayed, _console, _worktree, _sql) =
        start_live_acceptance_session(None).await;
    let limit_task = live_acceptance_task(
        MEASURED_IO_PROGRAM,
        &[LIVE_PYTHON_COMMAND_OPTION, LIVE_GUEST_SCRIPT, LIVE_MEMORY_LIMIT_MODE],
    );
    let observed_limit = session.run_guest_task(&limit_task).await;
    let ceiling = MEMORY_BYTES.to_string();
    let step = LIVE_MEMORY_STEP_BYTES.to_string();
    let memory_task = live_acceptance_task(
        MEASURED_IO_PROGRAM,
        &[LIVE_PYTHON_COMMAND_OPTION, LIVE_GUEST_SCRIPT, LIVE_MEMORY_MODE, &ceiling, &step],
    );
    let result = session.run_guest_task(&memory_task).await;
    let recovery = session.run_guest_task(&live_acceptance_task(LIVE_TRUE_PROGRAM, &[])).await;
    let report = session.stop(STOP_GRACE).await.expect("live teardown");
    assert!(report.guest_stopped);
    let observed_limit = observed_limit.expect("task memory limit");
    assert_eq!(observed_limit.exit_code, 0);
    let limit: u64 = String::from_utf8(observed_limit.stdout)
        .expect("memory limit text")
        .trim()
        .parse()
        .expect("finite memory limit");
    assert!(limit > LIVE_MEMORY_STEP_BYTES);
    assert!(limit <= MEMORY_BYTES - MEMORY_BYTES / LIVE_MEMORY_RESERVE_DIVISOR);
    let minimum_guest_memory = MEMORY_BYTES - LIVE_MEMORY_OVERHEAD_ALLOWANCE_BYTES;
    let minimum_reserve =
        (minimum_guest_memory / LIVE_MEMORY_RESERVE_DIVISOR).max(LIVE_MEMORY_MIN_RESERVE_BYTES);
    assert!(limit >= minimum_guest_memory - minimum_reserve);
    let result = result.expect("guest memory limit exit");
    assert_ne!(result.exit_code, 0);
    assert_eq!(recovery.expect("guest survived memory pressure").exit_code, 0);
}

#[tokio::test]
#[ignore]
async fn live_guest_large_stdout_survives_delayed_reader_in_order() {
    let (_root, session, _events, armed, delayed, _console, _worktree, _sql) =
        start_live_acceptance_session(None).await;
    armed.store(true, Ordering::Release);
    let size = LIVE_STDOUT_BYTES.to_string();
    let seed = LIVE_STDOUT_SEED.to_string();
    let task = live_acceptance_task(
        MEASURED_IO_PROGRAM,
        &[LIVE_PYTHON_COMMAND_OPTION, LIVE_GUEST_SCRIPT, LIVE_STDOUT_MODE, &size, &seed],
    );
    let result = session.run_guest_task(&task).await;
    let report = session.stop(STOP_GRACE).await.expect("live teardown");
    assert!(report.guest_stopped);
    assert!(delayed.load(Ordering::Acquire));
    let result = result.expect("large stdout result");
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout.len(), LIVE_STDOUT_BYTES);
    let expected: Vec<u8> =
        (0..LIVE_STDOUT_BYTES).map(|index| LIVE_STDOUT_SEED.wrapping_add(index as u8)).collect();
    assert_eq!(result.stdout, expected);
}

#[tokio::test]
#[ignore]
async fn live_guest_selected_cli_profile_stays_in_tmpfs_and_is_revoked() {
    const CLI: &str = "codex";
    const AUTH_PATH: &str = "/run/gitvane/codex/auth.json";
    const PROFILE_SCRIPT: &str = "import hashlib,json,os,pathlib\np=pathlib.Path('/run/gitvane/codex/auth.json')\nmounts=(line.split() for line in pathlib.Path('/proc/mounts').read_text().splitlines())\nrun=next((fields[2] for fields in mounts if fields[1]=='/run'),None)\nprint(json.dumps({'path':str(p),'sha256':hashlib.sha256(p.read_bytes()).hexdigest(),'mode':os.stat(p).st_mode&0o777,'run_fs':run}))";
    let mut token = [0_u8; 32];
    getrandom::fill(&mut token).expect("generated dummy credential");
    let token_hex = token.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let secret = format!("{{\"access_token\":\"{token_hex}\"}}").into_bytes();
    let needles = profile_credential_values(&secret);
    let profile = SelectedCliProfile::new(CLI.to_owned(), secret.clone()).expect("dummy profile");
    let (_root, session, mut events, _armed, _delayed, console, _worktree, sql) =
        start_live_acceptance_session(Some(profile)).await;
    let run_id = session.description().run_id;
    let before = sql
        .get_microvm_record_for_run(run_id)
        .await
        .expect("session record")
        .expect("recorded session");
    assert!(before.oauth_revoked_at_ms.is_none());
    let scratch = PathBuf::from(before.scratch_path);
    let task =
        live_acceptance_task(MEASURED_IO_PROGRAM, &[LIVE_PYTHON_COMMAND_OPTION, PROFILE_SCRIPT]);
    let result = session.run_guest_task(&task).await.expect("guest profile inspection");
    assert_eq!(result.exit_code, 0);
    assert!(result.stderr.is_empty());
    let observed: serde_json::Value =
        serde_json::from_slice(&result.stdout).expect("guest profile report");
    let expected_digest = format!("{:x}", sha2::Sha256::digest(&secret));
    assert_eq!(observed["path"].as_str(), Some(AUTH_PATH));
    assert_eq!(observed["sha256"].as_str(), Some(expected_digest.as_str()));
    assert_eq!(observed["mode"].as_u64(), Some(0o600));
    assert_eq!(observed["run_fs"].as_str(), Some("tmpfs"));
    let base = PathBuf::from(live_required("NGG_MICROVM_BENCH_ROOTFS"));
    for path in [scratch.as_path(), base.as_path()] {
        for needle in &needles {
            assert!(!live_artifact_contains_bytes(path, needle));
        }
    }
    let report = session.stop(STOP_GRACE).await.expect("live teardown");
    assert!(report.guest_stopped && report.overlay_removed && report.residue.is_empty());
    assert!(!scratch.exists());
    let after = sql
        .get_microvm_record_for_run(run_id)
        .await
        .expect("session record after stop")
        .expect("recorded session after stop");
    assert!(after.oauth_revoked_at_ms.is_some());
    let console_bytes = console.lock().expect("guest console");
    let console_bytes = console_bytes.as_ref().expect("captured guest console");
    assert!(!console_bytes.is_empty());
    for needle in &needles {
        assert!(!console_bytes.windows(needle.len()).any(|part| part == needle));
    }
    let mut event_count = 0;
    while let Ok(event) = events.try_recv() {
        event_count += 1;
        let line = format!("{event:?}");
        for needle in &needles {
            assert!(!line.as_bytes().windows(needle.len()).any(|part| part == needle));
        }
    }
    assert!(event_count > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_guest_egress_selected_model_package_and_denials_reach_run_stream() {
    const PROBE_RUNTIME: Duration = Duration::from_secs(90);
    const PROBE_OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
    const EXPECTED_DECISIONS: usize = 4;
    const MODEL_HOST: &str = "api.anthropic.com";
    const PACKAGE_HOST: &str = "registry.npmjs.org";
    const EXTERNAL_HOST: &str = "unlisted.example.org";
    const LAN_HOST: &str = LIVE_PRIVATE_EGRESS_HOST;
    const MODEL_ACCOUNT: &str = "11111111-1111-1111-1111-111111111111";
    const GUEST_PROBE: &str = r#"import json, socket, subprocess
targets = [("model", "11111111-1111-1111-1111-111111111111", "https://api.anthropic.com/v1/messages"), ("package", "", "https://registry.npmjs.org/gitvane"), ("external", "", "https://unlisted.example.org/"), ("lan", "", "https://pypi.org/")]
results = {}
for label, account, url in targets:
    result = subprocess.run(["/bin/gitvane-egress", account, "GET", url], capture_output=True, timeout=30)
    results[label] = result.returncode
for label, address in [("direct_external", "8.8.8.8"), ("direct_lan", "192.168.1.1")]:
    try:
        with socket.create_connection((address, 443), timeout=1):
            results[label] = "connected"
    except OSError:
        results[label] = "refused"
print(json.dumps(results, sort_keys=True), flush=True)
"#;

    let fixture = Fixture::new_on_live_scratch();
    let architecture = if cfg!(target_arch = "aarch64") {
        GuestArchitecture::Aarch64
    } else {
        GuestArchitecture::X86_64
    };
    let artifacts = live_session_artifacts(&fixture._root.path().join("native-egress-runtime"));
    let run_id = AgentRunId::from_bytes(RUN_BYTES);
    let description = SessionDescription::new(
        run_id,
        IsolationClass::MicroVm,
        architecture,
        std::env::var("NGG_MICROVM_BENCH_MANIFEST_SHA256").expect("manifest digest"),
    )
    .expect("description");
    let account = shared_types::account_registry::AccountId::try_from(MODEL_ACCOUNT.to_owned())
        .expect("selected account");
    let spec = SessionSpec::new(
        description,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        fixture.worktree.clone(),
        fixture._root.path().join("checkout"),
        artifacts,
        SessionCapacity::new(
            fixture.scratch_root.clone(),
            ResourceLimits::new(
                VCPUS,
                MEMORY_BYTES,
                512 * 1024 * 1024,
                OUTPUT_BYTES,
                PROBE_RUNTIME,
            )
            .expect("limits"),
        ),
        REVISION,
    )
    .expect("spec")
    .with_egress_account_id(Some(account.clone()));
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("sql store");
    let (_, revision) = sql.load_configured_account_registry_revision().expect("registry");
    sql.mutate_configured_account_registry(
        revision,
        store::AccountRegistryMutation::Add(shared_types::account_registry::AccountProfile {
            id: account,
            tool: shared_types::account_registry::AccountToolKind::ClaudeCode,
            label: "selected model".to_owned(),
            credential:
                shared_types::account_registry::AccountCredentialReference::SubscriptionProfile,
            enabled: true,
            concurrency_cap: 1,
            created_at_unix_seconds: 1,
            updated_at_unix_seconds: 1,
        }),
    )
    .expect("stored account");
    assert_eq!(
        sql.load_configured_account_registry().expect("loaded registry").accounts().len(),
        1
    );
    let transport = Arc::new(LiveEgressProbeTransport::new());
    let services = SessionServices::new(
        Arc::new(NativeSessionBackend),
        Arc::new(agents::microvm::session::SqlSessionRecords::new(Arc::clone(&sql))),
        Arc::new(
            gitvane_core::agent_run_egress::ProviderSessionGateway::configured_with_components(
                sql,
                Arc::new(LiveEgressResolver),
                Arc::new(LiveEgressHttpTransport),
            ),
        ),
        transport.clone(),
        Arc::new(agents::microvm::session::SystemSessionClock),
    );
    let (session, events) = MicroVmSession::start(spec, services).await.expect("native session");
    let mut task_stream = transport.take_task_stream();
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(
            WorkerProcessProfile::new(
                PathBuf::from("/bin/python3"),
                vec!["-c".into(), GUEST_PROBE.into()],
                Vec::new(),
            )
            .expect("probe profile"),
        ),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: PROBE_RUNTIME,
            termination_grace: STOP_GRACE,
            drain_deadline: PROBE_RUNTIME,
            output_updates: PROBE_OUTPUT_UPDATES,
        },
    })
    .expect("probe task");
    write_request(&mut task_stream, &task).expect("send task");
    let mut protocol =
        GuestTaskProtocol::with_output_updates(PROBE_OUTPUT_UPDATES).expect("task protocol");
    protocol.acknowledge(&mut task_stream).expect("guest acknowledgement");
    let mut output = Vec::new();
    loop {
        let (event, residue) = protocol
            .next(&mut task_stream, Instant::now() + PROBE_RUNTIME)
            .expect("guest task event");
        assert!(!residue);
        match event {
            SessionEvent::Stdout { bytes, .. } => output.extend_from_slice(bytes.as_slice()),
            SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. } => break,
            SessionEvent::Exited { outcome, .. } => panic!("guest probe failed: {outcome:?}"),
            _ => {}
        }
    }
    let result: serde_json::Value = serde_json::from_slice(&output).expect("guest probe output");
    assert_eq!(result["model"], 0);
    assert_eq!(result["package"], 0);
    assert_eq!(result["external"], 1);
    assert_eq!(result["lan"], 1);
    assert_eq!(result["direct_external"], "refused");
    assert_eq!(result["direct_lan"], "refused");
    let handle = session.into_run_handle(events, RunAttempt::new(1)).expect("run handle");
    let mut run_events = handle.take_micro_vm_events().expect("run events");
    drop(task_stream);
    handle.stop_micro_vm().await.expect("native stop");
    let mut decisions = Vec::new();
    loop {
        let event = tokio::time::timeout(PROBE_RUNTIME, run_events.recv())
            .await
            .expect("event deadline")
            .expect("run event");
        if matches!(event, SessionEvent::Exited { .. }) {
            break;
        }
        if matches!(event, SessionEvent::EgressAllowed { .. } | SessionEvent::EgressDenied { .. }) {
            decisions.push(event);
        }
    }
    assert_eq!(decisions.len(), EXPECTED_DECISIONS);
    assert!(decisions.iter().any(|event| matches!(event, SessionEvent::EgressAllowed { host, .. } if host.as_str() == MODEL_HOST)));
    assert!(decisions.iter().any(|event| matches!(event, SessionEvent::EgressAllowed { host, .. } if host.as_str() == PACKAGE_HOST)));
    assert!(decisions.iter().any(|event| matches!(event, SessionEvent::EgressDenied { host, reason: EgressDenyReason::HostNotAllowed, .. } if host.as_str() == EXTERNAL_HOST)));
    assert!(decisions.iter().any(|event| matches!(event, SessionEvent::EgressDenied { host, reason: EgressDenyReason::AddressForbidden, .. } if host.as_str() == LAN_HOST)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_guest_egress_dns_rebinding_refusal_reaches_run_stream() {
    const PROBE_RUNTIME: Duration = Duration::from_secs(90);
    const PROBE_OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
    const EXPECTED_DECISIONS: usize = 2;
    const STABLE_HOST: &str = "cache.nixos.org";
    const REBIND_HOST: &str = "registry.npmjs.org";
    const GUEST_PROBE: &str = r#"import json, subprocess
targets = [("stable", "https://cache.nixos.org/gitvane"), ("rebind", "https://registry.npmjs.org/gitvane")]
results = {}
for label, url in targets:
    result = subprocess.run(["/bin/gitvane-egress", "", "GET", url], capture_output=True, timeout=30)
    results[label] = result.returncode
print(json.dumps(results, sort_keys=True), flush=True)
"#;
    let fixture = Fixture::new_on_live_scratch();
    let architecture = if cfg!(target_arch = "aarch64") {
        GuestArchitecture::Aarch64
    } else {
        GuestArchitecture::X86_64
    };
    let description = SessionDescription::new(
        AgentRunId::from_bytes(RUN_BYTES),
        IsolationClass::MicroVm,
        architecture,
        std::env::var("NGG_MICROVM_BENCH_MANIFEST_SHA256").expect("manifest digest"),
    )
    .expect("description");
    let spec = SessionSpec::new(
        description,
        RepositoryLeaseFence::new(FENCE).expect("fence"),
        fixture.worktree.clone(),
        fixture._root.path().join("checkout"),
        live_session_artifacts(&fixture._root.path().join("native-egress-runtime")),
        SessionCapacity::new(
            fixture.scratch_root.clone(),
            ResourceLimits::new(
                VCPUS,
                MEMORY_BYTES,
                512 * 1024 * 1024,
                OUTPUT_BYTES,
                PROBE_RUNTIME,
            )
            .expect("limits"),
        ),
        REVISION,
    )
    .expect("spec");
    let sql = live_store(
        fixture._root.path(),
        AgentRunId::from_bytes(RUN_BYTES),
        LIVE_ACCEPTANCE_RUN_GROUP,
    )
    .await
    .expect("sql store");
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(LiveEgressProbeTransport::new());
    let services = SessionServices::new(
        Arc::new(NativeSessionBackend),
        Arc::new(agents::microvm::session::SqlSessionRecords::new(Arc::clone(&sql))),
        Arc::new(
            gitvane_core::agent_run_egress::ProviderSessionGateway::configured_with_components(
                sql,
                Arc::new(LiveRebindingResolver(Arc::clone(&calls))),
                Arc::new(LiveEgressHttpTransport),
            ),
        ),
        transport.clone(),
        Arc::new(agents::microvm::session::SystemSessionClock),
    );
    let (session, events) = MicroVmSession::start(spec, services).await.expect("native session");
    let mut task_stream = transport.take_task_stream();
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(
            WorkerProcessProfile::new(
                PathBuf::from("/bin/python3"),
                vec!["-c".into(), GUEST_PROBE.into()],
                Vec::new(),
            )
            .expect("probe profile"),
        ),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: PROBE_RUNTIME,
            termination_grace: STOP_GRACE,
            drain_deadline: PROBE_RUNTIME,
            output_updates: PROBE_OUTPUT_UPDATES,
        },
    })
    .expect("probe task");
    write_request(&mut task_stream, &task).expect("send task");
    let mut protocol =
        GuestTaskProtocol::with_output_updates(PROBE_OUTPUT_UPDATES).expect("protocol");
    protocol.acknowledge(&mut task_stream).expect("acknowledgement");
    let mut output = Vec::new();
    loop {
        let (event, residue) =
            protocol.next(&mut task_stream, Instant::now() + PROBE_RUNTIME).expect("guest event");
        assert!(!residue);
        match event {
            SessionEvent::Stdout { bytes, .. } => output.extend_from_slice(bytes.as_slice()),
            SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. } => break,
            SessionEvent::Exited { outcome, .. } => panic!("guest probe failed: {outcome:?}"),
            _ => {}
        }
    }
    let result: serde_json::Value = serde_json::from_slice(&output).expect("guest output");
    assert_eq!(result["stable"], 0);
    assert_eq!(result["rebind"], 1);
    assert_eq!(calls.load(Ordering::Acquire), 2);
    let handle = session.into_run_handle(events, RunAttempt::new(1)).expect("run handle");
    let mut run_events = handle.take_micro_vm_events().expect("run events");
    drop(task_stream);
    handle.stop_micro_vm().await.expect("native stop");
    let mut decisions = Vec::new();
    loop {
        let event = tokio::time::timeout(PROBE_RUNTIME, run_events.recv())
            .await
            .expect("event deadline")
            .expect("run event");
        if matches!(event, SessionEvent::Exited { .. }) {
            break;
        }
        if matches!(event, SessionEvent::EgressAllowed { .. } | SessionEvent::EgressDenied { .. }) {
            decisions.push(event);
        }
    }
    assert_eq!(decisions.len(), EXPECTED_DECISIONS);
    assert!(decisions.iter().any(|event| matches!(event,
        SessionEvent::EgressAllowed { host, .. } if host.as_str() == STABLE_HOST
    )));
    assert!(decisions.iter().any(|event| matches!(event,
        SessionEvent::EgressDenied {
            host,
            reason: EgressDenyReason::AddressForbidden,
            ..
        } if host.as_str() == REBIND_HOST
    )));
}

#[cfg(target_os = "linux")]
fn trust_fixture_sidecar_owner(artifacts: SessionArtifacts) -> SessionArtifacts {
    artifacts.with_trusted_sidecar_owner_for_test(
        agents::microvm::linux::SidecarOwnerPolicy::trusted_fixture_owner(unsafe {
            libc::geteuid()
        }),
    )
}

#[cfg(not(target_os = "linux"))]
fn trust_fixture_sidecar_owner(artifacts: SessionArtifacts) -> SessionArtifacts {
    artifacts
}

fn live_session_artifacts(runtime: &Path) -> SessionArtifacts {
    fs::DirBuilder::new().mode(PRIVATE_RUNTIME_MODE).create(runtime).expect("runtime directory");
    let sidecar = if cfg!(target_os = "linux") {
        Some((
            PathBuf::from(live_required("NGG_MICROVM_BENCH_SIDECAR_DIR")),
            live_required("NGG_MICROVM_BENCH_SIDECAR_SHA256"),
        ))
    } else {
        None
    };
    let manifest = PathBuf::from(live_required("NGG_MICROVM_BENCH_MANIFEST"));
    let (manifest_bytes, kernel_bytes, rootfs_bytes) = pinned_guest_sizes(&manifest);
    let artifacts = SessionArtifacts::new(
        SessionArtifactFiles {
            manifest,
            manifest_bytes,
            kernel: PathBuf::from(live_required("NGG_MICROVM_BENCH_KERNEL")),
            kernel_sha256: live_digest("NGG_MICROVM_BENCH_KERNEL_SHA256"),
            kernel_bytes,
            base_disk: PathBuf::from(live_required("NGG_MICROVM_BENCH_ROOTFS")),
            base_disk_sha256: live_digest("NGG_MICROVM_BENCH_ROOTFS_SHA256"),
            base_disk_bytes: rootfs_bytes,
        },
        sidecar,
        runtime.to_path_buf(),
    )
    .expect("live artifacts");
    trust_fixture_sidecar_owner(artifacts)
}

#[derive(Clone)]
struct LiveEgressResolver;

#[derive(Clone)]
struct LiveRebindingResolver(Arc<AtomicUsize>);

impl providers::egress::Resolver for LiveRebindingResolver {
    fn resolve(&self, host: &str) -> Result<Vec<std::net::IpAddr>> {
        let address = if host == "registry.npmjs.org" && self.0.fetch_add(1, Ordering::AcqRel) > 0 {
            LIVE_PRIVATE_EGRESS_ADDRESS
        } else {
            LIVE_PUBLIC_EGRESS_ADDRESS
        };
        Ok(vec![address.parse().expect("resolver address")])
    }

    fn duplicate(&self) -> Arc<dyn providers::egress::Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

const LIVE_PRIVATE_EGRESS_HOST: &str = "pypi.org";
const LIVE_PRIVATE_EGRESS_ADDRESS: &str = "192.168.1.1";
const LIVE_PUBLIC_EGRESS_ADDRESS: &str = "8.8.8.8";

impl providers::egress::Resolver for LiveEgressResolver {
    fn resolve(&self, host: &str) -> Result<Vec<std::net::IpAddr>> {
        let address = if host == LIVE_PRIVATE_EGRESS_HOST {
            LIVE_PRIVATE_EGRESS_ADDRESS
        } else {
            LIVE_PUBLIC_EGRESS_ADDRESS
        };
        Ok(vec![address.parse().expect("probe address")])
    }

    fn duplicate(&self) -> Arc<dyn providers::egress::Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

struct LiveEgressHttpTransport;

impl providers::egress::HttpTransport for LiveEgressHttpTransport {
    fn exchange<'a>(
        &'a self,
        _destination: &'a providers::egress::PinnedDestination,
        _request: &'a providers::egress::EgressRequest,
        _body: &'a [u8],
        _authorization: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    ) -> providers::egress::HttpFuture<'a> {
        Box::pin(async {
            Ok(providers::egress::HttpResponse {
                status: 200,
                location: None,
                body: providers::egress::EgressBody::Complete(b"ok".to_vec()),
            })
        })
    }
}

struct LiveEgressProbeTransport {
    inner: agents::microvm::session::NativeGuestTransport,
    task: Mutex<Option<Box<dyn VmStream>>>,
}

impl LiveEgressProbeTransport {
    fn new() -> Self {
        Self {
            inner: agents::microvm::session::NativeGuestTransport::new(),
            task: Mutex::new(None),
        }
    }

    fn take_task_stream(&self) -> Box<dyn VmStream> {
        self.task.lock().expect("task stream lock").take().expect("native task stream")
    }
}

impl GuestTransport for LiveEgressProbeTransport {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake> {
        self.inner.handshake(backend, description, nonce, mount_identity)
    }

    fn send(&self, frame: GuestFrame) -> Result<()> {
        self.inner.send(frame)
    }

    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame> {
        self.inner.exchange(frame)
    }

    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame> {
        self.inner.exchange_bounded(frame, timeout)
    }

    fn abort_exchange(&self) -> Result<()> {
        self.inner.abort_exchange()
    }

    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        self.inner.next()
    }

    fn close_stdin(&self, sequence: u64) -> Result<()> {
        self.inner.close_stdin(sequence)
    }

    fn close(&self, id: &MicroVmSessionId) -> Result<()> {
        self.inner.close(id)
    }

    fn open_mcp(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>> {
        self.inner.open_mcp(backend, hello)
    }

    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()> {
        self.inner.start_egress(backend, session, nonce, capability)?;
        let started = Instant::now();
        let stream = loop {
            match backend.connect_vsock(agents::microvm::backend::RELAY_PORT) {
                Ok(stream) => break stream,
                Err(_error) if started.elapsed() < Duration::from_secs(10) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        };
        *self.task.lock().expect("task stream lock") = Some(stream);
        Ok(())
    }
}

#[path = "session_host_rejection.rs"]
mod host_rejection;

const WEBSOCKET_ACCEPT: &str = "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
const WEBSOCKET_STATUS: u16 = 101;
const WEBSOCKET_LENGTH: u32 = u32::MAX - 2;
const WEBSOCKET_DATA_OPCODE: u8 = 3;

struct WebSocketGateway {
    body: Mutex<Option<GatewayEgressBody>>,
}

impl SessionGateway for WebSocketGateway {
    fn issue(
        &self,
        _session: &MicroVmSessionId,
        _nonce: &[u8],
        _revision: u64,
        _account_id: Option<&AccountId>,
    ) -> Result<Vec<u8>> {
        Ok(b"websocket capability".to_vec())
    }

    fn revoke(&self, _session: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }

    fn request(
        &self,
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
            if request.url == "https://allowed.example.test/" {
                return Ok(GatewayEgressOutcome {
                    decisions: Vec::new(),
                    response: Ok(GatewayEgressResponse {
                        status: TEST_EGRESS_OK_STATUS,
                        body: GatewayEgressBody::Complete(b"ok".to_vec()),
                    }),
                });
            }
            Ok(GatewayEgressOutcome {
                decisions: vec![GatewayEgressDecision {
                    host: EgressHost::try_from("chatgpt.com".to_owned())?,
                    verdict: GatewayEgressVerdict::Allowed {
                        status: WEBSOCKET_STATUS,
                        elapsed_ms: TEST_EGRESS_ELAPSED_MS,
                    },
                }],
                response: Ok(GatewayEgressResponse {
                    status: WEBSOCKET_STATUS,
                    body: self.body.lock().expect("body").take().expect("one upgrade"),
                }),
            })
        })
    }
}

#[tokio::test]
async fn websocket_egress_relays_duplex_bytes_and_cancels_upstream() {
    websocket_egress_exchange(false).await;
}

#[tokio::test]
async fn websocket_remote_close_tolerates_queued_client_close() {
    websocket_egress_exchange(true).await;
}

async fn websocket_egress_exchange(remote_end: bool) {
    const REQUEST_ID: u64 = 1;
    const DATA_SEQUENCE: u64 = 2;
    const CANCEL_SEQUENCE: u64 = 3;
    const CANCEL_OPCODE: u8 = 2;
    const STREAM_DATA: u8 = 1;
    const CHANNEL_CAPACITY: usize = 4;
    const MASKED_CLIENT_FRAME: &[u8] = b"\x81\x82\x01\x02\x03\x04ik";
    const SERVER_FRAME: &[u8] = b"\x81\x02ok";
    let mut fixture = Fixture::new(None);
    let (upstream, receiver) = mpsc::channel(CHANNEL_CAPACITY);
    let (sender, mut outbound) = mpsc::channel(CHANNEL_CAPACITY);
    fixture.gateway_service = Arc::new(WebSocketGateway {
        body: Mutex::new(Some(GatewayEgressBody::WebSocket {
            accept: WEBSOCKET_ACCEPT.to_owned(),
            sender,
            receiver,
        })),
    });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        REQUEST_ID,
        egress_request_with_credit(
            "https://chatgpt.com/backend-api/codex/responses",
            b"websocket capability",
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    let header = wait_for_egress_frames(&replies, REQUEST_ID, 1).await;
    assert_eq!(header.len(), 1);
    assert_eq!(
        header[0],
        [
            WEBSOCKET_STATUS.to_be_bytes().as_slice(),
            WEBSOCKET_LENGTH.to_be_bytes().as_slice(),
            WEBSOCKET_ACCEPT.as_bytes()
        ]
        .concat()
    );
    let data = [&[WEBSOCKET_DATA_OPCODE], REQUEST_ID.to_be_bytes().as_slice(), MASKED_CLIENT_FRAME]
        .concat();
    queue_egress_frame(&session, &nonce, &frames, &available, DATA_SEQUENCE, data);
    assert_eq!(
        tokio::time::timeout(EVENT_WAIT, outbound.recv())
            .await
            .expect("outbound deadline")
            .expect("outbound data"),
        MASKED_CLIENT_FRAME
    );
    let acknowledgement = wait_for_egress_frames(&replies, REQUEST_ID, 2).await;
    assert_eq!(acknowledgement.len(), 2);
    assert_eq!(acknowledgement[1], vec![WEBSOCKET_DATA_OPCODE]);
    upstream.send(Ok(Some(SERVER_FRAME.to_vec()))).await.expect("server data");
    let received = wait_for_egress_frames(&replies, REQUEST_ID, 3).await;
    assert_eq!(received.len(), 3);
    assert_eq!(received[2], [&[STREAM_DATA], SERVER_FRAME].concat());
    if remote_end {
        upstream.send(Ok(None)).await.expect("remote EOF");
        let terminal = wait_for_egress_frames(&replies, REQUEST_ID, 4).await;
        assert_eq!(terminal.len(), 4);
        assert_eq!(terminal[3], vec![0]);
        queue_egress_frame(
            &session,
            &nonce,
            &frames,
            &available,
            CANCEL_SEQUENCE,
            [&[WEBSOCKET_DATA_OPCODE], REQUEST_ID.to_be_bytes().as_slice(), MASKED_CLIENT_FRAME]
                .concat(),
        );
        const FOLLOWUP_SEQUENCE: u64 = 4;
        queue_egress_frame(
            &session,
            &nonce,
            &frames,
            &available,
            FOLLOWUP_SEQUENCE,
            egress_request_with_credit(
                "https://allowed.example.test/",
                b"websocket capability",
                TEST_EGRESS_MAILBOX_CREDITS,
            ),
        );
        let followup = wait_for_egress_frames(&replies, FOLLOWUP_SEQUENCE, 1).await;
        assert_eq!(followup.len(), 1);
        assert_eq!(&followup[0][..2], &TEST_EGRESS_OK_STATUS.to_be_bytes());
        session.stop(STOP_GRACE).await.expect("stop after late close");
        return;
    }
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        CANCEL_SEQUENCE,
        [&[CANCEL_OPCODE], REQUEST_ID.to_be_bytes().as_slice()].concat(),
    );
    tokio::time::timeout(EVENT_WAIT, upstream.closed()).await.expect("upstream cancelled");
    assert_eq!(
        tokio::time::timeout(EVENT_WAIT, outbound.recv()).await.expect("outbound cancelled"),
        None
    );
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn websocket_data_without_an_upgraded_request_is_refused() {
    const REQUEST_ID: u64 = 1;
    let fixture = Fixture::new(None);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, mut events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        REQUEST_ID,
        [&[WEBSOCKET_DATA_OPCODE], REQUEST_ID.to_be_bytes().as_slice(), b"data"].concat(),
    );
    let mut population = 0;
    let exit = tokio::time::timeout(EVENT_WAIT, async {
        while let Some(event) = events.recv().await {
            population += 1;
            if let SessionEvent::Exited { outcome, .. } = event {
                return outcome;
            }
        }
        panic!("terminal event missing");
    })
    .await
    .expect("refusal deadline");
    assert!(population > 0);
    assert!(matches!(exit, GuestExit::HostRejected { .. }));
    session.stop(STOP_GRACE).await.expect("stop");
}

#[tokio::test]
async fn websocket_upload_backpressure_preserves_peer_requests_and_cancellation() {
    const REQUEST_ID: u64 = 1;
    const UPLOAD_SEQUENCE: u64 = 2;
    const PEER_SEQUENCE: u64 = 3;
    const CANCEL_SEQUENCE: u64 = 4;
    const CHANNEL_CAPACITY: usize = 1;
    const CANCEL_OPCODE: u8 = 2;
    let mut fixture = Fixture::new(None);
    let (upstream, receiver) = mpsc::channel(CHANNEL_CAPACITY);
    let (sender, mut outbound) = mpsc::channel(CHANNEL_CAPACITY);
    sender.try_send(b"pending upstream write".to_vec()).expect("fill upload queue");
    fixture.gateway_service = Arc::new(WebSocketGateway {
        body: Mutex::new(Some(GatewayEgressBody::WebSocket {
            accept: WEBSOCKET_ACCEPT.to_owned(),
            sender,
            receiver,
        })),
    });
    fixture.services = SessionServices::new(
        Arc::clone(&fixture.backend_service),
        Arc::clone(&fixture.record_service),
        Arc::clone(&fixture.gateway_service),
        Arc::clone(&fixture.transport_service),
        Arc::clone(&fixture.clock_service),
    );
    let replies = Arc::clone(&fixture.egress_replies);
    let frames = Arc::clone(&fixture.frames);
    let available = Arc::clone(&fixture.frames_available);
    let nonce = Arc::clone(&fixture.guest_nonce);
    let (session, _events) =
        MicroVmSession::start(fixture.spec, fixture.services).await.expect("start");
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        REQUEST_ID,
        egress_request_with_credit(
            "https://chatgpt.com/backend-api/codex/responses",
            b"websocket capability",
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    assert_eq!(wait_for_egress_frames(&replies, REQUEST_ID, 1).await.len(), 1);
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        UPLOAD_SEQUENCE,
        [&[WEBSOCKET_DATA_OPCODE], REQUEST_ID.to_be_bytes().as_slice(), b"blocked upload"].concat(),
    );
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        PEER_SEQUENCE,
        egress_request_with_credit(
            "https://allowed.example.test/",
            b"websocket capability",
            TEST_EGRESS_MAILBOX_CREDITS,
        ),
    );
    let peer = wait_for_egress_frames(&replies, PEER_SEQUENCE, 1).await;
    assert_eq!(peer.len(), 1);
    assert_eq!(&peer[0][..2], &TEST_EGRESS_OK_STATUS.to_be_bytes());
    queue_egress_frame(
        &session,
        &nonce,
        &frames,
        &available,
        CANCEL_SEQUENCE,
        [&[CANCEL_OPCODE], REQUEST_ID.to_be_bytes().as_slice()].concat(),
    );
    tokio::time::timeout(EVENT_WAIT, upstream.closed()).await.expect("upstream cancelled");
    assert_eq!(outbound.recv().await.expect("initial queued upload"), b"pending upstream write");
    assert_eq!(
        tokio::time::timeout(EVENT_WAIT, outbound.recv()).await.expect("upload cancelled"),
        None
    );
    session.stop(STOP_GRACE).await.expect("stop");
}

fn profile_credential_values(profile: &[u8]) -> Vec<Vec<u8>> {
    let profile: serde_json::Value = serde_json::from_slice(profile).expect("profile JSON");
    let values: Vec<_> = profile
        .as_object()
        .expect("profile object")
        .values()
        .map(|value| value.as_str().expect("credential value").as_bytes().to_vec())
        .collect();
    assert!(!values.is_empty());
    assert!(values.iter().all(|value| !value.is_empty()));
    values
}

#[path = "session_lifecycle.rs"]
mod session_lifecycle;
