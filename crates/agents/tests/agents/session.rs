use std::collections::VecDeque;
use std::fs;
use std::future::Future;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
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
    BackendDriver, BackendHandle, GuestExitFuture, GuestLayerDisk, ShareBinding, VmStream,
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
    MicroVmRunner, MicroVmSession, NativeSessionBackend, ResourceLimits, SelectedCliProfile,
    SessionArtifactFiles, SessionArtifacts, SessionBackend, SessionCapacity, SessionClock,
    SessionFuture, SessionGateway, SessionRecords, SessionServices, SessionSpec,
    await_guest_task_close_bounded, cli_ack_timeout, guest_subscription_command,
    read_handshake_frame_bounded, validate_preview_snapshot_mount,
};

use agents::microvm::task_protocol::{GuestTaskProtocol, MAX_INPUT_BYTES, write_request};
use agents::{
    AccountLease, AgentCliDriver, AgentEnvironmentCommand, AgentEnvironmentRun, AgentLaunchRequest,
    AgentResumeRequest, AgentRunner, CodexDriver, ContainedFuture, ContainedWorkerBackend,
    ContainedWorkerSession, GuestCommandSpec, GuestLaunchProfile, GuestRunLaunch, GuestStdinMode,
    GuestTask, LaneLaunch, LeaseResult, LeaseService, LeaseStatus, RepositoryLeaseFence,
    RunContext, RunLaunch, RunStartFence, RunnerExitEvidence, RunnerLiveness, RunnerOutputFrame,
    RunnerStopVerdict, SystemLeaseClock, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile, WorkerTiming, WorktreeAuthority, start_owned_contained_worker,
};
use git_engine::{AgentWorktreeIdentity, MICROVM_WORKTREE_GIT_DIRECTORY};
use git2::{Repository, Signature};
use sha2::Digest;
use shared_errors::microvm::ResidueKind;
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
    EgressDenyReason, EgressHost, GuestArchitecture, GuestExit, MicroVmState, ScratchUsage,
    SessionDescription, SessionEvent, TeardownReport, TeardownResidue,
};
use shared_types::remote_workers::WorkerOutcome;
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry, McpServerDefinition,
    McpServerTransport, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, StackId, StackOperationId,
};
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

const MCP_TEST_HELLO: &[u8] = b"{\"runId\":\"ready\"}\n";
const MCP_CANCELLED_RELEASE_DEADLINE: Duration = Duration::from_secs(1);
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

const NATIVE_READ_DEADLINE: Duration = Duration::from_secs(1);
const NATIVE_SILENT_DEADLINE: Duration = Duration::from_millis(20);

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

const RUN_BYTES: [u8; 16] = [31; 16];
const WORKTREE_BYTES: [u8; 16] = [41; 16];
const FENCE: u64 = 17;
const RECOVERY_ATTEMPT: u64 = 1;
const VCPUS: u8 = 2;
const MEMORY_BYTES: u64 = 512 * 1024 * 1024;
const SCRATCH_BYTES: u64 = 4096;
const OUTPUT_BYTES: u64 = 64 * 1024;
const STREAM_FRAME_BYTES: usize = 512;
const RUNTIME: Duration = Duration::from_secs(60);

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
const GUEST_MCP_TOOL_NAME: &str = "repository_status";
const GUEST_MCP_EXPIRATION: i64 = i64::MAX;
const GUEST_MCP_ACTIVATION_TIME: i64 = 1;
const GUEST_MCP_FILE_PATH: &str = "tools/server";
const GUEST_MCP_FILE_BYTES: &[u8] = b"\x7fELFguest executable bytes";
const GUEST_MCP_FILE_MODE: u32 = 0o700;
const DIGEST_BYTES: usize = 32;
const SESSION_ID_HEX_BYTES: usize = 32;
const SESSION_EVENT_QUEUE_CAPACITY: usize = 32;
const QUEUE_FILL_WAIT: Duration = Duration::from_millis(100);
const EVENT_WAIT: Duration = Duration::from_secs(2);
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
const CODEX_GUEST_OVERRIDE: &str = "--skip-git-repo-check";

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
const FAILED_STATE_LOG: &str = "failed";
const EXPECTED_STOP_SCAN_COUNT: usize = 1;
const SCAN_OUTPUT: &[u8] = b"scan-progress";
const INVALID_SCAN_EGRESS_REQUEST: &[u8] = b"{}";
const MOUNT_LINK: &str = "outside-link";
const MOUNT_OUTSIDE_FILE: &str = "README.md";
const FIRST_EVENT_SEQUENCE: u64 = 1;

const SUCCESS_EXIT_CODE: i32 = 0;
const DESCENDANT_COMMAND: &str = "/bin/sleep";
const DESCENDANT_SECONDS: &str = "30";
#[cfg(target_os = "linux")]
const PROC_START_FIELD_INDEX: usize = 19;

type Log = Arc<Mutex<Vec<&'static str>>>;
type GatewayStream = mpsc::Receiver<Result<Option<Vec<u8>>>>;
type EgressReply = (u64, Vec<u8>);
type EgressReplies = Arc<Mutex<Vec<EgressReply>>>;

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
const MEASURED_IO_PROGRAM: &str = "/bin/python3";
const GUEST_REQUEST_PREFIX_BYTES: usize = 4;
const GUEST_REQUEST_COMMAND_INDEX: usize = 8;
const GUEST_REQUEST_WORKSPACE_INDEX: usize = 23;
const GUEST_REQUEST_SETUP_MODE: u8 = 2;
const GUEST_REQUEST_AGENT_OVERLAY_MODE: u8 = 3;
const GUEST_CLI_REQUEST_MAGIC: &[u8] = b"GVT2";
const GUEST_BUNDLE_REQUEST_MAGIC: &[u8] = b"GVT3";
const GUEST_ACK_FRAME_BYTES: usize = 8;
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
    SlowGuestMcp,
    BadProfileAck,
    StaleProfileAck,
    Identity,
    MountHardlink,
    MountSwapped,
    MountMissing,
    TransportClose,
}

struct FakeBackend {
    log: Log,
    failure: Option<Failure>,
    stop_fails: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
    launch_gate: Arc<(Mutex<bool>, Condvar)>,
    worktree_path: PathBuf,
    checkout_path: PathBuf,
    mounted_root: Arc<Mutex<Option<MountReport>>>,
    mounted_path: Arc<Mutex<Option<PathBuf>>>,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    doorbell_reply: Arc<Mutex<Vec<u8>>>,
    blocked_guest_read: Arc<AtomicBool>,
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
        self.refuse(Failure::Sandbox, MicroVmStage::Preflight)
    }

    fn launch(
        &self,
        _spec: &mut SessionSpec,
        _share: &agents::microvm::share::WorktreeShare,
        _scratch: &agents::microvm::overlay::ScratchLayer,
    ) -> Result<BackendHandle> {
        self.log.lock().expect("log").push("launch");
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
        self.refuse(Failure::Launch, MicroVmStage::Boot)?;
        Ok(BackendHandle::from_driver(Box::new(FakeDriver {
            log: Arc::clone(&self.log),
            stop_fails: Arc::clone(&self.stop_fails),
            early_exit: Arc::clone(&self.early_exit),
            doorbell_requests: Arc::clone(&self.doorbell_requests),
            doorbell_reply: Arc::clone(&self.doorbell_reply),
            blocked_guest_read: Arc::clone(&self.blocked_guest_read),
            failure: self.failure,
            identity: self.failure == Some(Failure::Identity),
            binding: if matches!(self.failure, Some(Failure::MountSwapped | Failure::MountMissing))
            {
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
    early_exit: Arc<AtomicBool>,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    doorbell_reply: Arc<Mutex<Vec<u8>>>,
    blocked_guest_read: Arc<AtomicBool>,
    failure: Option<Failure>,
    identity: bool,
    binding: ShareBinding,
}

impl BackendDriver for FakeDriver {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        Ok(Some(b"guest startup console".to_vec()))
    }

    fn probe_liveness(&self) -> Result<bool> {
        Ok(!self.early_exit.load(Ordering::Acquire))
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
            if !self.early_exit.load(Ordering::Acquire) {
                std::future::pending::<()>().await;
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
            blocked_guest_read: Arc::clone(&self.blocked_guest_read),
            cli_request: false,
            close_channel: std::os::unix::net::UnixStream::pair().expect("close channel"),
        }))
    }
}

struct FakeDoorbellStream {
    reply: Cursor<Vec<u8>>,
    log: Log,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    blocked_guest_read: Arc<AtomicBool>,
    cli_request: bool,
    close_channel: (std::os::unix::net::UnixStream, std::os::unix::net::UnixStream),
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
        self.requests.lock().expect("requests").push(bytes.to_vec());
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
            blocked_guest_read: Arc::clone(&self.blocked_guest_read),
            cli_request: self.cli_request,
            close_channel: (self.close_channel.0.try_clone()?, self.close_channel.1.try_clone()?),
        }))
    }
}

struct FakeRecords {
    log: Log,
    failure: Option<Failure>,
    records: Arc<Mutex<Vec<MicroVmRecord>>>,
    worktree_path: PathBuf,
    resume_record: Arc<Notify>,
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
        Box::pin(async move {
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
        Box::pin(async move {
            let records = records.lock().expect("records");
            Ok(records.iter().find(|row| row.session.session_id == id).cloned())
        })
    }

    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>> {
        let records = Arc::clone(&self.records);
        Box::pin(async move { Ok(records.lock().expect("records").clone()) })
    }
}

struct FakeGateway {
    log: Log,
    expected_account: Option<shared_types::account_registry::AccountId>,
}

const SETUP_ALLOWED_HOST: &str = "registry.npmjs.org";
const REFRESH_REQUEST_URL: &str = "https://auth.openai.com/oauth/token";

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
        _session: MicroVmSessionId,
        _nonce: [u8; HOST_NONCE_BYTES],
        _revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_> {
        Box::pin(async move {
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
    failure: Option<Failure>,
    stream_frames: usize,
    egress_payloads: Vec<Vec<u8>>,
    egress_replies: EgressReplies,
    frames: Arc<Mutex<VecDeque<GuestFrame>>>,
    frames_available: Arc<Notify>,
    ready_empty_frames: Arc<AtomicBool>,
    ready_sequence: Arc<AtomicU64>,
    guest_nonce: Arc<Mutex<Option<[u8; HOST_NONCE_BYTES]>>>,
    guest_session_id: Mutex<Option<MicroVmSessionId>>,
    profile_frames: Arc<Mutex<Vec<Vec<u8>>>>,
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
        }
        let mut accepted = GuestHandshake {
            version: PROTOCOL_VERSION,
            session_id: description.session_id.clone(),
            nonce: nonce.to_vec(),
            manifest_digest: MANIFEST_DIGEST.to_owned(),
            mount_root,
        };
        if self.failure == Some(Failure::HandshakeNonce) {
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
        for (index, payload) in self.egress_payloads.iter().enumerate() {
            let frame = GuestFrame::new(
                GuestChannel::Egress,
                description.session_id.clone(),
                *nonce,
                (index + 1) as u64,
                payload.clone(),
                agents::microvm::protocol::FrameLimits::default(),
            )
            .expect("egress frame");
            self.frames.lock().expect("frames").push_back(frame);
        }
        Ok(accepted)
    }

    fn send(&self, frame: GuestFrame) -> Result<()> {
        if frame.channel() == GuestChannel::Egress {
            self.egress_replies
                .lock()
                .expect("egress replies")
                .push((frame.sequence(), frame.payload().to_vec()));
        }
        if frame.channel() == GuestChannel::Stdio(StdioChannel::Stdin) {
            self.log.lock().expect("log").push("stdin");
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
        if self.failure == Some(Failure::BadProfileAck)
            && frame.payload().starts_with(b"oauth-install:")
        {
            payload.push(b'!');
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

    fn open_mcp(&self, _backend: &BackendHandle, _hello: &[u8]) -> Result<Box<dyn VmStream>> {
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
    records: Arc<Mutex<Vec<MicroVmRecord>>>,
    profile_frames: Arc<Mutex<Vec<Vec<u8>>>>,
    egress_replies: EgressReplies,
    doorbell_requests: Arc<Mutex<Vec<Vec<u8>>>>,
    doorbell_reply: Arc<Mutex<Vec<u8>>>,
    blocked_guest_read: Arc<AtomicBool>,
    frames: Arc<Mutex<VecDeque<GuestFrame>>>,
    frames_available: Arc<Notify>,
    ready_empty_frames: Arc<AtomicBool>,
    ready_sequence: Arc<AtomicU64>,
    guest_nonce: Arc<Mutex<Option<[u8; HOST_NONCE_BYTES]>>>,
    launch_gate: Arc<(Mutex<bool>, Condvar)>,
    resume_record: Arc<Notify>,
    stop_fails: Arc<AtomicBool>,
    early_exit: Arc<AtomicBool>,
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
    egress_payloads: Vec<Vec<u8>>,
}

impl Fixture {
    fn new(failure: Option<Failure>) -> Self {
        Self::build(
            FixtureSetup {
                failure,
                stream_frames: 0,
                output_bytes: OUTPUT_BYTES,
                egress_payloads: Vec::new(),
            },
            None,
        )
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
                egress_payloads: Vec::new(),
            },
            Some(&parent),
        )
    }

    fn new_with_output_limit(stream_frames: usize, output_bytes: u64) -> Self {
        Self::build(
            FixtureSetup {
                failure: None,
                stream_frames,
                output_bytes,
                egress_payloads: Vec::new(),
            },
            None,
        )
    }

    fn new_with_egress_payloads(egress_payloads: Vec<Vec<u8>>) -> Self {
        Self::build(
            FixtureSetup {
                failure: None,
                stream_frames: 0,
                output_bytes: OUTPUT_BYTES,
                egress_payloads,
            },
            None,
        )
    }

    fn build(setup: FixtureSetup, parent: Option<&Path>) -> Self {
        let FixtureSetup { failure, stream_frames, output_bytes, egress_payloads } = setup;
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
        let limits = ResourceLimits::new(VCPUS, MEMORY_BYTES, SCRATCH_BYTES, output_bytes, RUNTIME)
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
        let records = Arc::new(Mutex::new(Vec::new()));
        let profile_frames = Arc::new(Mutex::new(Vec::new()));
        let egress_replies = Arc::new(Mutex::new(Vec::new()));
        let doorbell_requests = Arc::new(Mutex::new(Vec::new()));
        let doorbell_reply = Arc::new(Mutex::new(DOORBELL_REPLY.to_vec()));
        let blocked_guest_read = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(Mutex::new(VecDeque::new()));
        let frames_available = Arc::new(Notify::new());
        let ready_empty_frames = Arc::new(AtomicBool::new(false));
        let ready_sequence = Arc::new(AtomicU64::new(FIRST_EVENT_SEQUENCE));
        let guest_nonce = Arc::new(Mutex::new(None));
        let launch_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let resume_record = Arc::new(Notify::new());
        let stop_fails = Arc::new(AtomicBool::new(false));
        let early_exit = Arc::new(AtomicBool::new(false));
        let exchange_active = Arc::new(AtomicBool::new(false));
        let mounted_root = Arc::new(Mutex::new(None));
        let mounted_path = Arc::new(Mutex::new(None));
        let stdin_closes = Arc::new(Mutex::new(Vec::new()));
        let backend_service: Arc<dyn SessionBackend> = Arc::new(FakeBackend {
            log: Arc::clone(&log),
            failure,
            stop_fails: Arc::clone(&stop_fails),
            early_exit: Arc::clone(&early_exit),
            launch_gate: Arc::clone(&launch_gate),
            worktree_path: worktree.canonical_path.clone(),
            checkout_path: checkout,
            mounted_root: Arc::clone(&mounted_root),
            mounted_path: Arc::clone(&mounted_path),
            doorbell_requests: Arc::clone(&doorbell_requests),
            doorbell_reply: Arc::clone(&doorbell_reply),
            blocked_guest_read: Arc::clone(&blocked_guest_read),
        });
        let record_service: Arc<dyn SessionRecords> = Arc::new(FakeRecords {
            log: Arc::clone(&log),
            failure,
            records: Arc::clone(&records),
            worktree_path: worktree.canonical_path.clone(),
            resume_record: Arc::clone(&resume_record),
        });
        let gateway_service: Arc<dyn SessionGateway> =
            Arc::new(FakeGateway { log: Arc::clone(&log), expected_account: None });
        let transport_service: Arc<dyn GuestTransport> = Arc::new(FakeTransport {
            log: Arc::clone(&log),
            failure,
            stream_frames,
            egress_payloads,
            egress_replies: Arc::clone(&egress_replies),
            frames: Arc::clone(&frames),
            frames_available: Arc::clone(&frames_available),
            ready_empty_frames: Arc::clone(&ready_empty_frames),
            ready_sequence: Arc::clone(&ready_sequence),
            guest_nonce: Arc::clone(&guest_nonce),
            guest_session_id: Mutex::new(None),
            profile_frames: Arc::clone(&profile_frames),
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
            records,
            profile_frames,
            egress_replies,
            doorbell_requests,
            doorbell_reply,
            blocked_guest_read,
            frames,
            frames_available,
            ready_empty_frames,
            ready_sequence,
            guest_nonce,
            launch_gate,
            resume_record,
            stop_fails,
            early_exit,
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
async fn selected_account_reaches_session_gateway_issue() {
    const ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";

    let fixture = Fixture::new(None);
    let account = shared_types::account_registry::AccountId::try_from(ACCOUNT_ID.to_owned())
        .expect("account id");
    let gateway = Arc::new(FakeGateway {
        log: Arc::clone(&fixture.log),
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
async fn output_quota_emits_truncation_before_exit() {
    let fixture = Fixture::new_with_output_limit(3, STREAM_FRAME_BYTES as u64);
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
    let fixture = Fixture::new_with_output_limit(0, REVALIDATION_OUTPUT_BYTES);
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
    let fixture = Fixture::new_with_egress_payloads(vec![egress_json_with_credit(
        payload,
        TEST_EGRESS_MAILBOX_CREDITS,
    )]);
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
    let fixture = Fixture::new_with_egress_payloads(payloads);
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
#[test]
fn recovery_reaps_proven_processes_and_removes_runtime_and_scratch() {
    let fixture = Fixture::new(None);
    let id = fixture.spec.description().session_id.clone();
    let mut vm = std::process::Command::new("sleep").arg("30").spawn().expect("vm child");
    let mut sidecar = std::process::Command::new("sleep").arg("30").spawn().expect("sidecar child");
    let runtime_root = fixture._root.path().join("runtime");
    fs::create_dir(&runtime_root).expect("runtime root");
    let directory_name = &id.as_str()[..SESSION_DIRECTORY_ID_BYTES];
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

use super::measurement_harness;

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
const LIVE_CODEX: &str = "codex";
const LIVE_CODEX_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
const LIVE_CODEX_RUNTIME: Duration = Duration::from_secs(300);
const LIVE_EVENT_DEADLINE: Duration = Duration::from_secs(90);
const LIVE_MODEL_ACCOUNT: &str = "11111111-1111-1111-1111-111111111111";
const LIVE_UNLISTED_HOST: &str = "unlisted.example.org";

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

fn pinned_guest_manifest(path: &Path) -> (u64, shared_types::guest_manifest::GuestManifest) {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .expect("guest manifest")
        .take(shared_types::guest_manifest::MAX_GUEST_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .expect("guest manifest bytes");
    let manifest =
        shared_types::guest_manifest::decode_guest_manifest(&bytes).expect("guest manifest schema");
    (bytes.len() as u64, manifest)
}

fn pinned_guest_sizes(path: &Path) -> (u64, u64, u64) {
    let (bytes, manifest) = pinned_guest_manifest(path);
    (bytes, manifest.kernel_bytes(), manifest.rootfs_shipped_bytes())
}

fn live_codex_layer() -> GuestLayerDisk {
    let path = PathBuf::from(live_required("NGG_MICROVM_BENCH_MANIFEST"));
    let (_, manifest) = pinned_guest_manifest(&path);
    let layer =
        manifest.layers().iter().find(|layer| layer.name() == LIVE_CODEX).expect("codex layer");
    GuestLayerDisk::new(
        LIVE_CODEX.to_owned(),
        PathBuf::from(live_required("NGG_MICROVM_BENCH_CODEX_LAYER")),
        layer.sha256_bytes().expect("codex layer digest"),
        layer.shipped_bytes(),
    )
}

type LiveSession = (
    TempDir,
    MicroVmSession,
    tokio::sync::mpsc::Receiver<SessionEvent>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<Mutex<Option<Vec<u8>>>>,
    PathBuf,
    Arc<store::SqlStore>,
);

async fn start_live_acceptance_session(
    selected_profile: Option<SelectedCliProfile>,
) -> LiveSession {
    let fixture = Fixture::new_on_live_scratch();
    let run_id = AgentRunId::generate().expect("run id");
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("live store");
    let configure = |spec: SessionSpec| match selected_profile {
        Some(profile) => spec.with_selected_cli_profile(profile),
        None => spec,
    };
    start_live_session(fixture, run_id, sql, (MEMORY_BYTES, RUNTIME), Vec::new(), configure).await
}

async fn start_live_session(
    fixture: Fixture,
    run_id: AgentRunId,
    sql: Arc<store::SqlStore>,
    (memory_bytes, runtime): (u64, Duration),
    layers: Vec<GuestLayerDisk>,
    configure: impl FnOnce(SessionSpec) -> SessionSpec,
) -> LiveSession {
    let Fixture { _root: root, worktree, scratch_root, gateway_service, .. } = fixture;
    let artifacts = live_session_artifacts(&root.path().join("runtime")).with_layers(layers);
    let architecture = if cfg!(target_arch = "aarch64") {
        GuestArchitecture::Aarch64
    } else {
        GuestArchitecture::X86_64
    };
    let description = SessionDescription::new(
        run_id,
        IsolationClass::MicroVm,
        architecture,
        live_required("NGG_MICROVM_BENCH_MANIFEST_SHA256"),
    )
    .expect("live description");
    let limits = ResourceLimits::new(
        VCPUS,
        memory_bytes,
        LIVE_SCRATCH_BYTES,
        agents::microvm::task_protocol::MAX_OUTPUT_BYTES as u64,
        runtime,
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
    let spec = configure(spec);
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

fn add_live_account(
    sql: &store::SqlStore,
    tool: shared_types::account_registry::AccountToolKind,
) -> AccountId {
    let id = AccountId::try_from(LIVE_MODEL_ACCOUNT.to_owned()).expect("selected account");
    let (_, revision) = sql.load_configured_account_registry_revision().expect("registry");
    sql.mutate_configured_account_registry(
        revision,
        store::AccountRegistryMutation::Add(shared_types::account_registry::AccountProfile {
            id: id.clone(),
            tool,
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
    id
}

fn collect_live_events(
    mut events: tokio::sync::mpsc::Receiver<SessionEvent>,
) -> tokio::task::JoinHandle<Vec<SessionEvent>> {
    tokio::spawn(async move {
        let mut collected = Vec::new();
        while let Some(event) = events.recv().await {
            let exited = matches!(event, SessionEvent::Exited { .. });
            collected.push(event);
            if exited {
                break;
            }
        }
        collected
    })
}

async fn inspect_live_codex_profile(session: &MicroVmSession) -> serde_json::Value {
    const PROFILE_SCRIPT: &str = "import hashlib,json,os,pathlib\np=pathlib.Path('/run/gitvane/codex/auth.json')\nmounts=(line.split() for line in pathlib.Path('/proc/mounts').read_text().splitlines())\nrun=next((fields[2] for fields in mounts if fields[1]=='/run'),None)\nprint(json.dumps({'path':str(p),'sha256':hashlib.sha256(p.read_bytes()).hexdigest(),'mode':os.stat(p).st_mode&0o777,'run_fs':run}))";
    let task =
        live_acceptance_task(MEASURED_IO_PROGRAM, &[LIVE_PYTHON_COMMAND_OPTION, PROFILE_SCRIPT]);
    let result = session.run_guest_task(&task).await.expect("guest profile inspection");
    assert_eq!(result.exit_code, 0);
    assert!(result.stderr.is_empty());
    let observed: serde_json::Value =
        serde_json::from_slice(&result.stdout).expect("guest profile report");
    assert_eq!(observed["path"].as_str(), Some("/run/gitvane/codex/auth.json"));
    assert_eq!(observed["mode"].as_u64(), Some(0o600));
    assert_eq!(observed["run_fs"].as_str(), Some("tmpfs"));
    observed
}

async fn stop_live_session_without_credential_trace(
    session: MicroVmSession,
    events: tokio::task::JoinHandle<Vec<SessionEvent>>,
    console: &Mutex<Option<Vec<u8>>>,
    sql: &store::SqlStore,
    needles: &[Vec<u8>],
) -> Vec<SessionEvent> {
    assert!(!needles.is_empty());
    let run_id = session.description().run_id;
    let before = sql
        .get_microvm_record_for_run(run_id)
        .await
        .expect("session record")
        .expect("recorded session");
    assert!(before.oauth_revoked_at_ms.is_none());
    let scratch = PathBuf::from(before.scratch_path);
    let base = PathBuf::from(live_required("NGG_MICROVM_BENCH_ROOTFS"));
    for path in [scratch.as_path(), base.as_path()] {
        for needle in needles {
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
    let console_bytes = console.lock().expect("guest console").take().expect("guest console bytes");
    assert!(!console_bytes.is_empty());
    let events = tokio::time::timeout(LIVE_EVENT_DEADLINE, events)
        .await
        .expect("event deadline")
        .expect("session events");
    assert!(!events.is_empty());
    let event_lines = format!("{events:?}").into_bytes();
    for needle in needles {
        for bytes in [&console_bytes, &event_lines] {
            assert!(!bytes.windows(needle.len()).any(|part| part == needle));
        }
    }
    events
}

#[tokio::test]
#[ignore]
async fn live_guest_reads_embedded_manifest_from_base_image() {
    const BASE_WRITE_SCRIPT: &str = "import errno\ntry: open('/gitvane-write-probe','w')\nexcept OSError as error: print(errno.errorcode[error.errno],end='')";
    let (_root, session, _events, _armed, _delayed, console, _worktree, _sql) =
        start_live_acceptance_session(None).await;
    let start_kind = session.vm_start_timing().expect("start kind").kind;
    let task = live_acceptance_task(
        MEASURED_IO_PROGRAM,
        &[LIVE_PYTHON_COMMAND_OPTION, LIVE_GUEST_SCRIPT, LIVE_MANIFEST_MODE],
    );
    let result = session.run_guest_task(&task).await;
    let write = session
        .run_guest_task(&live_acceptance_task(
            MEASURED_IO_PROGRAM,
            &[LIVE_PYTHON_COMMAND_OPTION, BASE_WRITE_SCRIPT],
        ))
        .await;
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
    assert_eq!(write.expect("guest base write probe").stdout, b"EROFS");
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
    let (secret, profile) = generated_codex_profile();
    let (_root, session, events, _armed, _delayed, console, _worktree, sql) =
        start_live_acceptance_session(Some(profile)).await;
    let observed = inspect_live_codex_profile(&session).await;
    let expected_digest = format!("{:x}", sha2::Sha256::digest(&secret));
    assert_eq!(observed["sha256"].as_str(), Some(expected_digest.as_str()));
    let needles = profile_credential_values(&secret);
    let events = collect_live_events(events);
    stop_live_session_without_credential_trace(session, events, &console, &sql, &needles).await;
}

fn generated_codex_profile() -> (Vec<u8>, SelectedCliProfile) {
    let mut token = [0_u8; 32];
    getrandom::fill(&mut token).expect("generated dummy credential");
    let token_hex = token.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let secret = format!("{{\"access_token\":\"{token_hex}\"}}").into_bytes();
    let profile =
        SelectedCliProfile::new(LIVE_CODEX.to_owned(), secret.clone()).expect("dummy profile");
    (secret, profile)
}

fn live_codex_command(account: &AccountId, model: &str, prompt: &str) -> GuestCommandSpec {
    let model = ModelField::new(model.to_owned()).expect("model");
    let prompt = BoundedText::new(prompt.to_owned()).expect("prompt");
    let request = AgentLaunchRequest::new(
        AgentRunInput::new(prompt, Vec::new()).expect("run input"),
        vec![model.clone()],
        vec![
            ("CODEX_HOME".to_owned(), "/run/gitvane/codex".to_owned()),
            ("GITVANE_EGRESS_ACCOUNT_ID".to_owned(), account.as_str().to_owned()),
        ],
    )
    .expect("launch request");
    let command = CodexDriver::new(model, None).guest_launch(&request).expect("codex launch");
    guest_subscription_command(&command, LIVE_CODEX).expect("guest codex command")
}

async fn start_live_codex_session(
    fixture: Fixture,
    run_id: AgentRunId,
    sql: Arc<store::SqlStore>,
    account: AccountId,
    profile: SelectedCliProfile,
) -> LiveSession {
    start_live_session(
        fixture,
        run_id,
        sql,
        (LIVE_CODEX_MEMORY_BYTES, LIVE_CODEX_RUNTIME),
        vec![live_codex_layer()],
        |spec| spec.with_selected_cli_profile(profile).with_egress_account_id(Some(account)),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_guest_codex_layer_runs_with_tmpfs_profile_and_refused_egress() {
    let mut fixture = Fixture::new_on_live_scratch();
    let run_id = AgentRunId::generate().expect("run id");
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("live store");
    let account = add_live_account(&sql, shared_types::account_registry::AccountToolKind::Codex);
    fixture.gateway_service = Arc::new(
        gitvane_core::agent_run_egress::ProviderSessionGateway::configured_with_components(
            Arc::clone(&sql),
            Arc::new(LiveEgressResolver),
            Arc::new(LiveEgressHttpTransport),
        ),
    );
    let (secret, profile) = generated_codex_profile();
    let (_root, session, events, _armed, _delayed, console, _worktree, sql) =
        start_live_codex_session(fixture, run_id, sql, account.clone(), profile).await;
    let events = collect_live_events(events);
    inspect_live_codex_profile(&session).await;
    let url = format!("https://{LIVE_UNLISTED_HOST}/");
    let refused = session
        .run_guest_task(&live_acceptance_task(
            "/bin/gitvane-egress",
            &[account.as_str(), "GET", url.as_str()],
        ))
        .await
        .expect("guest egress probe");
    assert_eq!(refused.exit_code, 1);
    let command = GuestCommandSpec {
        arguments: vec!["--version".to_owned()],
        stdin: Vec::new(),
        ..live_codex_command(&account, CONTAINED_MODEL, "version probe")
    };
    let version = session.run_guest_cli_for_test(&command).await.expect("codex version");
    assert_eq!(version.exit_code, 0, "{}", String::from_utf8_lossy(&version.stderr));
    assert_eq!(
        String::from_utf8(version.stdout).expect("version text").split_whitespace().last(),
        Some(agents::CODEX_CLI_VERSION)
    );
    let needles = profile_credential_values(&secret);
    let events =
        stop_live_session_without_credential_trace(session, events, &console, &sql, &needles).await;
    assert!(!events.iter().any(|event| matches!(event, SessionEvent::EgressAllowed { .. })));
    assert!(events.iter().any(|event| matches!(
        event,
        SessionEvent::EgressDenied { host, reason: EgressDenyReason::HostNotAllowed, .. }
            if host.as_str() == LIVE_UNLISTED_HOST
    )));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_guest_codex_exec_replies_through_the_subscription_account() {
    const REPLY: &str = "gitvane-live-ready";
    const MODEL_HOSTS: [&str; 3] = ["chatgpt.com", "gov.chatgpt.com", "auth.openai.com"];
    let source = PathBuf::from(live_required("NGG_MICROVM_CODEX_AUTH_FILE"));
    let model = live_required("NGG_MICROVM_CODEX_MODEL");
    let tool = shared_types::account_registry::AccountToolKind::Codex;
    let mut fixture = Fixture::new_on_live_scratch();
    let run_id = AgentRunId::generate().expect("run id");
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("live store");
    let account = add_live_account(&sql, tool);
    let data_dir = fixture._root.path().join("codex-account");
    let profile_root = gitvane_core::model_providers::model_provider_profile_root(&data_dir);
    let directory = profile_root.join(account.directory_name());
    fs::DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_RUNTIME_MODE)
        .create(&directory)
        .expect("profile directory");
    let credential = directory.join("auth.json");
    fs::copy(source, &credential).expect("credential copy");
    fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).expect("credential mode");
    let transport: Arc<dyn providers::transport::HttpTransport> = Arc::new(
        providers::transport::ReqwestTransport::new(
            providers::transport::TransportConfig::default(),
        )
        .expect("refresh transport"),
    );
    let profile = gitvane_core::agent_run_setup::selected_cli_profile_from_store(
        &sql, &data_dir, &account, &transport,
    )
    .await
    .expect("subscription profile");
    let effective = agents::read_selected_cli_credential(tool, &profile_root, &directory)
        .expect("effective credential");
    let effective: serde_json::Value = serde_json::from_slice(&effective).expect("credential JSON");
    let needles = ["access_token", "refresh_token"].map(|name| {
        let value = effective["tokens"][name].as_str().expect("credential token");
        assert!(!value.is_empty());
        value.as_bytes().to_vec()
    });
    fixture.gateway_service = Arc::new(
        gitvane_core::agent_run_egress::ProviderSessionGateway::configured(Arc::clone(&sql))
            .with_profile_root(profile_root),
    );
    let (_root, session, events, _armed, _delayed, console, _worktree, sql) =
        start_live_codex_session(fixture, run_id, sql, account.clone(), profile).await;
    let events = collect_live_events(events);
    inspect_live_codex_profile(&session).await;
    let prompt = format!("Reply with exactly {REPLY} and nothing else. Do not run any command.");
    let started = Instant::now();
    let result = session
        .run_guest_cli_for_test(&live_codex_command(&account, &model, &prompt))
        .await
        .expect("codex exec");
    eprintln!("GITVANE_CODEX_EXEC_MS={}", started.elapsed().as_millis());
    for needle in &needles {
        for bytes in [&result.stdout, &result.stderr] {
            assert!(!bytes.windows(needle.len()).any(|part| part == needle));
        }
    }
    let output = String::from_utf8(result.stdout).expect("codex event stream");
    let errors = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.exit_code, 0, "{output}\n{errors}");
    assert_eq!(agents::final_agent_reply(&output).expect("final agent reply").trim(), REPLY);
    let events =
        stop_live_session_without_credential_trace(session, events, &console, &sql, &needles).await;
    let allowed = events
        .iter()
        .filter_map(|event| match event {
            SessionEvent::EgressAllowed { host, .. } => Some(host.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(allowed.contains(&MODEL_HOSTS[0]), "{allowed:?}");
    assert!(allowed.iter().all(|host| MODEL_HOSTS.contains(host)), "{allowed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_guest_egress_selected_model_package_and_denials_reach_run_stream() {
    const PROBE_RUNTIME: Duration = Duration::from_secs(90);
    const PROBE_OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
    const EXPECTED_DECISIONS: usize = 4;
    const MODEL_HOST: &str = "api.anthropic.com";
    const PACKAGE_HOST: &str = "registry.npmjs.org";
    const LAN_HOST: &str = LIVE_PRIVATE_EGRESS_HOST;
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
    let sql = live_store(fixture._root.path(), run_id, LIVE_ACCEPTANCE_RUN_GROUP)
        .await
        .expect("sql store");
    let account =
        add_live_account(&sql, shared_types::account_registry::AccountToolKind::ClaudeCode);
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
    .with_egress_account_id(Some(account));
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
    assert!(decisions.iter().any(|event| matches!(event, SessionEvent::EgressDenied { host, reason: EgressDenyReason::HostNotAllowed, .. } if host.as_str() == LIVE_UNLISTED_HOST)));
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
