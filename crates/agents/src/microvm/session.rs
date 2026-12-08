use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use git_engine::AgentWorktreeIdentity;
use rustix::fs::{Mode, OFlags, open, openat};
use serde::{Deserialize, Serialize};
use shared_errors::microvm::ResidueKind;
use shared_errors::{AgentRunError, InvalidRequestSite};
use shared_errors::{
    AgentToolingRejection, Error, HostFailureCause, HostFailureSource, HostOperation,
    HostPredicate, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result,
};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
use shared_types::microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestExit, MicroVmState, ScratchUsage,
    SessionDescription, SessionEvent, TeardownReport, TeardownResidue, read_bounded_sha256,
};
use shared_types::user_guest_layer::UserLayerAttachment;
use store::{
    AgentEnvironmentCache, MicroVmRecord, NewMicroVmRecord, SelectedAgentEnvironmentSnapshot,
    SqlStore,
};
use tokio::sync::{Semaphore, mpsc, watch};

use crate::cli_driver::{
    ANTHROPIC_BASE_URL_KEY, AgentCliDriver, AgentLaunchRequest, CODEX_STDIN_ARGUMENT,
    ClaudeCodeDriver, CodexDriver, GUEST_EGRESS_ACCOUNT_KEY, GuestStdinMode,
};
use crate::conflict_delivery::{STAGED_CONFLICT_BUNDLE_PATH_ENV, launch_descriptor};
use crate::guest_mcp::{GuestMcpLaunch, GuestMcpRun, GuestMcpVm, prepare_guest_servers};
#[cfg(target_os = "macos")]
use crate::process::{current_process_identity_json, process_identity_live_json};
use crate::{
    AgentEnvironmentCommand, AgentRunFuture, AgentRunner, GuestCommandSpec, LaneLaunch,
    MicroVmBackendHandle, RepositoryLeaseFence, RunContext, RunHandle, RunnerExitEvidence,
    RunnerLiveness, RunnerStopProof, RunnerStopReport,
};
use crate::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession, GuestTask,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
};
use shared_errors::{WorkerError, WorkerResult};

use super::backend::{
    BackendHandle, BackendSpec, BootTraceKind, DevicePlan, EGRESS_PORT, GuestArtifacts,
    GuestLayerDisk, GuestResources, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES, MAX_VCPUS,
    MIN_MEMORY_BYTES, MIN_VCPUS, RELAY_PORT, SHA256_BYTES, ShareBinding, VmStartTiming, VmStream,
};
use super::overlay::{BaseImage, ScratchLayer, ScratchQuota, ScratchRoot};
use super::protocol::{
    FrameLimits, GuestChannel, GuestFrame, GuestFrameValidator, GuestHandshake, HOST_NONCE_BYTES,
    MountIdentity, StdioChannel,
};
use super::share::{WorktreeShare, scan_held_tree};
use super::task_protocol::{self, GuestTaskProtocol};

const MIN_LIMIT: u64 = 1;
const MAX_OUTPUT_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_KERNEL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_BASE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const SINGLE_LINK: u64 = 1;
const ROOT_UID: u32 = 0;
const MAX_RUNTIME: Duration = Duration::from_secs(24 * 60 * 60);
const EVENT_QUEUE_CAPACITY: usize = 32;
const TERMINAL_EVENT_RESERVATION: usize = 1;
const TRUNCATION_EVENT_RESERVATION: usize = 1;
const OUTPUT_EVENT_RESERVATION: usize = TERMINAL_EVENT_RESERVATION + TRUNCATION_EVENT_RESERVATION;
const EMPTY_FRAME_CHARGE_BYTES: u64 = 1;
const SIGNAL_EXIT_BASE: i32 = 128;
const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(5);
const ENVIRONMENT_SETUP_RUNTIME: Duration = Duration::from_secs(15 * 60);
const ENVIRONMENT_SETUP_STOP_WINDOW: Duration = Duration::from_secs(5);
const ENVIRONMENT_GUEST_BIN: &str = "/bin";
const ENVIRONMENT_LAYER_ROOT: &str = "/run/gitvane/layers";
const ENVIRONMENT_PATH_KEY: &str = "PATH";
const ENVIRONMENT_STAGE_KEY: &str = "GITVANE_SETUP_STAGE";
const ENVIRONMENT_DIGEST_PREFIX: &str = "sha256:";
const ENVIRONMENT_PATH_SEPARATOR: &str = ":";
const PROFILE_REVOKE_TIMEOUT: Duration = Duration::from_secs(2);
const PROFILE_INSTALL_TIMEOUT: Duration = Duration::from_secs(2);
const CLI_ACK_DEADLINE: Duration = Duration::from_secs(10);
const CONTROL_STOP_SEND_TIMEOUT: Duration = Duration::from_secs(1);
const GUEST_MCP_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(2);
const GUEST_MCP_INSTALL_COMMAND: &[u8] = b"mcp-install:";
const GUEST_MCP_REVOKE_COMMAND: &[u8] = b"mcp-revoke:";
const GUEST_MCP_REVOKED_REPLY: &[u8] = b"mcp-revoked:";
const GUEST_MCP_RESIDUE: &str = "guest-mcp";
const WORKTREE_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const MAX_PENDING_EGRESS_REQUESTS: usize = 8;
const MAX_PENDING_EGRESS_REFUSALS: usize = 2;
const FLOW_LIMIT_EVENT_RESERVATION: usize = MAX_PENDING_EGRESS_REFUSALS + 1;
const EGRESS_WRITE_TIMEOUT: Duration = Duration::from_secs(1);
const EGRESS_EVENT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_QUEUED_EGRESS_REPLY_FRAMES: usize = 64;
const EGRESS_REQUEST: u8 = 0;
const EGRESS_CREDIT: u8 = 1;
const EGRESS_CANCEL: u8 = 2;
const EGRESS_DUPLEX_DATA: u8 = 3;
const EGRESS_UPLOAD_CREDIT: u8 = 3;
const MAX_RETIRED_EGRESS_UPGRADES: usize = 64;
const EGRESS_UPLOAD_ACK_OVERLAP: usize = 2;
const MAX_PENDING_EGRESS_UPLOADS: usize = MAX_PENDING_EGRESS_REQUESTS * EGRESS_UPLOAD_ACK_OVERLAP;
const MAX_EGRESS_DUPLEX_CHUNK_BYTES: usize = 64 * 1024;
const EGRESS_WEBSOCKET_STATUS: u16 = 101;
const EGRESS_WEBSOCKET_ACCEPT_BYTES: usize = 28;
const INVALID_EGRESS_HOST: &str = "<invalid>";
const EGRESS_OPCODE_BYTES: usize = std::mem::size_of::<u8>();
const EGRESS_CREDIT_BYTES: usize = std::mem::size_of::<u32>();
const EGRESS_ERROR_REPLY_CREDITS: usize = 1;
const CONTROL_EXIT: &[u8] = b"exit";
const CONTROL_CAPABILITY: &[u8] = b"capability:";
const CONTROL_HELLO: &[u8] = b"hello:";
const CONTROL_OUTPUT_REGISTRATION: &[u8] = b"output";
const OUTPUT_READY_MESSAGE: &[u8] = b"gitvane-service: session ready\n";
const CONTROL_STDIN_CLOSED: &[u8] = b"stdin-closed";
const CONTROL_PROFILE_INSTALL: &[u8] = b"oauth-install:";
const CONTROL_PROFILE_INSTALLED: &[u8] = b"oauth-installed:";
const CONTROL_PROFILE_REVOKE: &[u8] = b"oauth-revoke:";
const CONTROL_PROFILE_REVOKED: &[u8] = b"oauth-revoked:";
const CODEX_PROGRAM: &str = "/bin/codex";
const CLAUDE_PROGRAM: &str = "/bin/claude";
const CODEX_CLI: &str = "codex";
const CLAUDE_CLI: &str = "claude";
const CLAUDE_CLI_LAYER: &str = "claude-code";
const CODEX_HOME_KEY: &str = "CODEX_HOME";
const CODEX_REFRESH_TOKEN_URL_KEY: &str = "CODEX_REFRESH_TOKEN_URL_OVERRIDE";
const CODEX_REFRESH_GUEST_ROUTE: &str = "http://127.0.0.1:43175/codex-auth";
const CODEX_CA_CERTIFICATE_KEY: &str = "CODEX_CA_CERTIFICATE";
const CLAUDE_CONFIG_DIR_KEY: &str = "CLAUDE_CONFIG_DIR";
pub(crate) const CODEX_GUEST_PROFILE: &str = "/run/gitvane/codex";
const CODEX_GUEST_CA_CERTIFICATE: &str = "/run/gitvane/egress-ca.pem";
pub(crate) const CLAUDE_GUEST_PROFILE: &str = "/run/gitvane/claude";
const MAX_CLI_ID_BYTES: usize = 64;
const PROFILE_SEQUENCE: u64 = OUTPUT_SEQUENCE_START + OUTPUT_SEQUENCE_STEP;
const PROFILE_RESIDUE: &str = "oauth-profile";
const EGRESS_STATUS_BYTES: usize = 2;
const EGRESS_LENGTH_BYTES: usize = 4;
const EGRESS_REQUEST_ID_BYTES: usize = std::mem::size_of::<u64>();
const EGRESS_RESPONSE_HEADER_BYTES: usize = EGRESS_STATUS_BYTES + EGRESS_LENGTH_BYTES;
const EGRESS_RESPONSE_CHUNK_BYTES: usize = shared_types::microvm::MAX_SESSION_EVENT_BYTES
    - EGRESS_REQUEST_ID_BYTES
    - EGRESS_RESPONSE_HEADER_BYTES;
const EGRESS_DENIED_STATUS: u16 = 403;
const EGRESS_UNAVAILABLE_STATUS: u16 = 503;
const EGRESS_STREAM_LENGTH: u32 = u32::MAX;
const EGRESS_CHUNKED_LENGTH: u32 = EGRESS_STREAM_LENGTH - 1;
const EGRESS_WEBSOCKET_LENGTH: u32 = EGRESS_STREAM_LENGTH - 2;
const EGRESS_STREAM_DATA: u8 = 1;
const EGRESS_STREAM_END: u8 = 0;
const EGRESS_STREAM_FAILED: u8 = 2;
const MAX_EGRESS_STREAM_BYTES: usize = 64 * 1024 * 1024;
const CLEAN_CANCELLATION_RESIDUE_COUNT: usize = 1;
const GATEWAY_RESIDUE: &str = "gateway";
const STDIN_RESIDUE: &str = "stdin";
const EXIT_REQUEST_RESIDUE: &str = "exit-request";
#[cfg(target_os = "linux")]
const SIDECAR_MANIFEST: &str = "manifest.json";
const RECORD_IDENTITY_PREFIX: &str = "session:";
#[cfg(target_os = "macos")]
const MACOS_PROCESS_IDENTITY_PREFIX: &str = "pid:";
#[cfg(target_os = "macos")]
const MACOS_HOST_BINARY_NAMES: &[&str] = &[
    "GitVane",
    "ngg",
    "gitvane",
    "gitvane-structural-helper",
    shared_types::daemon_artifact::DAEMON_ARTIFACT_FILENAME,
    shared_types::cli_artifact::CLI_ARTIFACT_FILENAME,
];
const OUTPUT_SEQUENCE_START: u64 = 2;
const OUTPUT_SEQUENCE_STEP: u64 = 1;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersistedRecoveryIdentity {
    session_id: String,
    run_fence: u64,
    backend: String,
    #[serde(default)]
    backend_exited: bool,
}

const OUTPUT_READER_NAME: &str = "gitvane-vm-output";
const EGRESS_READER_NAME: &str = "gitvane-vm-egress";
const TASK_READER_NAME: &str = "gitvane-vm-task-output";
const TASK_CONNECT_WAIT: Duration = Duration::from_secs(30);
const TASK_CONNECT_POLL: Duration = Duration::from_millis(50);
const SESSION_CONNECT_WAIT: Duration = Duration::from_secs(30);
const LINKED_WORKTREE_GIT_MARKER: &str = ".git";

pub type SessionEvents = mpsc::Receiver<SessionEvent>;
pub type SessionFuture<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

#[derive(Clone)]
struct WorkerVmConfig {
    architecture: shared_types::microvm::GuestArchitecture,
    manifest_digest: String,
    artifacts: SessionArtifacts,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
}

struct WorkerVmState {
    backend: Option<Arc<BackendHandle>>,
    scratch: Option<ScratchLayer>,
    scratch_usage: ScratchUsage,
    attempted_launch: bool,
    cleaned: bool,
    guest_residue: bool,
}

pub struct MicroVmWorkerBackend {
    config: Result<WorkerVmConfig>,
    sessions: Arc<Mutex<BTreeMap<MicroVmSessionId, Arc<Mutex<WorkerVmState>>>>>,
}

impl MicroVmWorkerBackend {
    pub fn unavailable(refusal: Error) -> Self {
        Self { config: Err(refusal), sessions: Arc::new(Mutex::new(BTreeMap::new())) }
    }

    pub fn new(
        architecture: shared_types::microvm::GuestArchitecture,
        manifest_digest: String,
        artifacts: SessionArtifacts,
        scratch_root: ScratchRoot,
        limits: ResourceLimits,
    ) -> Result<Self> {
        artifacts.verify(architecture, &manifest_digest)?;
        Ok(Self {
            config: Ok(WorkerVmConfig {
                architecture,
                manifest_digest,
                artifacts,
                scratch_root,
                limits,
            }),
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    fn config(&self) -> Result<&WorkerVmConfig> {
        self.config.as_ref().map_err(Clone::clone)
    }
}

struct NativeWorkerSession {
    id: MicroVmSessionId,
    stream: Arc<Mutex<Box<dyn VmStream>>>,
    events: Option<mpsc::Receiver<Result<SessionEvent>>>,
    state: Arc<Mutex<WorkerVmState>>,
    sessions: Arc<Mutex<BTreeMap<MicroVmSessionId, Arc<Mutex<WorkerVmState>>>>>,
    grace: Duration,
}

impl ContainedWorkerSession for NativeWorkerSession {
    fn session_id(&self) -> MicroVmSessionId {
        self.id.clone()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let stream = Arc::clone(&self.stream);
        let reader_stream = Arc::clone(&stream);
        let state = Arc::clone(&self.state);
        let id = self.id.clone();
        let acknowledge_id = id.clone();
        let events = &mut self.events;
        let request = task_protocol::encode_request(task);
        let output_updates = task.limits().output_updates;
        let runtime = task.limits().max_runtime;
        Box::pin(async move {
            let request = request?;
            tokio::task::spawn_blocking(move || {
                let mut stream = lock(&stream, &acknowledge_id)?;
                stream
                    .write_all(&request)
                    .map_err(|_| failed(MicroVmStage::Stream, &acknowledge_id))?;
                GuestTaskProtocol::new().acknowledge(&mut *stream)
            })
            .await
            .map_err(|_| failed(MicroVmStage::Handshake, &id))??;
            let deadline = Instant::now() + runtime + task_protocol::FRAME_DRAIN;
            let (sender, receiver) = mpsc::channel(EVENT_QUEUE_CAPACITY);
            let reader_id = id.clone();
            let _reader = std::thread::Builder::new()
                .name(TASK_READER_NAME.to_owned())
                .spawn(move || {
                    read_worker_events(
                        reader_stream,
                        state,
                        reader_id,
                        output_updates,
                        deadline,
                        sender,
                    )
                })
                .map_err(|_| failed(MicroVmStage::Stream, &id))?;
            *events = Some(receiver);
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        let id = self.id.clone();
        let events = &mut self.events;
        Box::pin(async move {
            let receiver = events.as_mut().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
            receiver.recv().await.transpose()
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        let state = Arc::clone(&self.state);
        let sessions = Arc::clone(&self.sessions);
        let id = self.id.clone();
        let stop_id = id.clone();
        let grace = self.grace;
        Box::pin(async move {
            let report =
                tokio::task::spawn_blocking(move || stop_worker_state(&state, &stop_id, grace))
                    .await
                    .map_err(|_| failed(MicroVmStage::Stop, &id))??;
            if clean(&report) {
                let _removed = lock(&sessions, &id)?
                    .remove(&id)
                    .ok_or_else(|| failed(MicroVmStage::Stop, &id))?;
            }
            Ok(report)
        })
    }
}

fn read_worker_events(
    stream: Arc<Mutex<Box<dyn VmStream>>>,
    state: Arc<Mutex<WorkerVmState>>,
    id: MicroVmSessionId,
    output_updates: usize,
    deadline: std::time::Instant,
    sender: mpsc::Sender<Result<SessionEvent>>,
) {
    let mut protocol = match GuestTaskProtocol::with_output_updates(output_updates) {
        Ok(protocol) => protocol,
        Err(error) => {
            let _sent = sender.blocking_send(Err(error));
            return;
        }
    };
    forward_worker_events(
        || {
            let stream = lock(&stream, &id)?;
            let descriptor =
                guest_stream_fd(&**stream).ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
            let mut reader = DeadlineVmReader { descriptor, deadline };
            protocol.next(&mut reader, deadline)
        },
        || {
            let mut stream = lock(&stream, &id)?;
            await_guest_task_close_bounded(&mut **stream, &id, deadline)
        },
        || {
            lock(&state, &id)?.guest_residue = true;
            Ok(())
        },
        sender,
    );
}

struct DeadlineVmReader<'a> {
    descriptor: BorrowedFd<'a>,
    deadline: Instant,
}

impl Read for DeadlineVmReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let millis = remaining.as_millis().min(i32::MAX as u128) as i32;
            let mut pollfd =
                libc::pollfd { fd: self.descriptor.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let ready = unsafe { libc::poll(&mut pollfd, 1, millis.max(1)) };
            if ready > 0 {
                if pollfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                let received = unsafe {
                    libc::recv(
                        self.descriptor.as_raw_fd(),
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                        libc::MSG_DONTWAIT,
                    )
                };
                if received >= 0 {
                    return Ok(received as usize);
                }
                let error = io::Error::last_os_error();
                if !matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) {
                    return Err(error);
                }
            }
            if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(io::Error::last_os_error());
            }
        }
    }
}

pub fn await_guest_task_close_bounded(
    stream: &mut dyn VmStream,
    id: &MicroVmSessionId,
    deadline: Instant,
) -> Result<()> {
    let descriptor = guest_stream_fd(stream).ok_or_else(|| failed(MicroVmStage::Stream, id))?;
    let mut reader = DeadlineVmReader { descriptor, deadline };
    task_protocol::await_close(&mut reader, deadline)
}

pub fn read_handshake_frame_bounded(
    stream: &mut dyn VmStream,
    id: &MicroVmSessionId,
    timeout: Duration,
) -> Result<GuestFrame> {
    let descriptor = guest_stream_fd(stream).ok_or_else(|| failed(MicroVmStage::Handshake, id))?;
    let deadline = Instant::now() + timeout;
    let mut reader = DeadlineVmReader { descriptor, deadline };
    GuestFrame::read_from(&mut reader, FrameLimits::default()).map_err(|error| match error {
        Error::MicroVmRefused { reason, .. } => refused(MicroVmStage::Handshake, reason),
        error => error,
    })
}

pub fn read_output_ready_bounded(
    stream: &mut dyn VmStream,
    id: &MicroVmSessionId,
    nonce: &[u8; HOST_NONCE_BYTES],
) -> Result<()> {
    let frame = read_handshake_frame_bounded(stream, id, CLI_ACK_DEADLINE)?;
    if frame.channel() != GuestChannel::Stdio(StdioChannel::Stdout)
        || frame.session_id() != id
        || frame.nonce() != nonce
        || frame.sequence() != OUTPUT_SEQUENCE_STEP
        || frame.payload() != OUTPUT_READY_MESSAGE
    {
        return Err(refused(MicroVmStage::Handshake, MicroVmRefusal::InvalidGuestProtocol));
    }
    Ok(())
}

pub fn forward_worker_events(
    mut read: impl FnMut() -> Result<(SessionEvent, bool)>,
    mut await_close: impl FnMut() -> Result<()>,
    mut mark_residue: impl FnMut() -> Result<()>,
    sender: mpsc::Sender<Result<SessionEvent>>,
) {
    loop {
        let decoded = read();
        let (event, residue) = match decoded {
            Ok(value) => value,
            Err(error) => {
                let _ = sender.blocking_send(Err(error));
                break;
            }
        };
        if residue && let Err(error) = mark_residue() {
            let _ = sender.blocking_send(Err(error));
            break;
        }
        let terminal = matches!(event, SessionEvent::Exited { .. });
        if terminal && let Err(error) = await_close() {
            let _ = sender.blocking_send(Err(error));
            break;
        }
        if sender.blocking_send(Ok(event)).is_err() || terminal {
            break;
        }
    }
}

impl ContainedWorkerBackend for MicroVmWorkerBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        task_protocol::encode_request(task).map_err(WorkerError::Operation)?;
        let config = self.config().map_err(WorkerError::Operation)?;
        config
            .artifacts
            .verify(config.architecture, &config.manifest_digest)
            .map_err(WorkerError::Operation)?;
        #[cfg(target_os = "macos")]
        super::macos::check_virtualization_entitlement().map_err(WorkerError::Operation)?;
        #[cfg(target_os = "linux")]
        {
            super::linux::LinuxHost::check_kvm(&super::linux::RealLinuxHost)
                .map_err(WorkerError::Operation)?;
            super::linux::LinuxHost::check_user_namespace(&super::linux::RealLinuxHost)
                .map_err(WorkerError::Operation)?;
        }
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())
    }

    fn start(
        &self,
        id: MicroVmSessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async move {
            let config = self.config()?.clone();
            let state = Arc::new(Mutex::new(WorkerVmState {
                backend: None,
                scratch: None,
                scratch_usage: ScratchUsage::NotMeasured,
                attempted_launch: false,
                cleaned: false,
                guest_residue: false,
            }));
            let mut sessions = lock(&self.sessions, &id)?;
            match sessions.entry(id.clone()) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Arc::clone(&state));
                }
                std::collections::btree_map::Entry::Occupied(_) => {
                    return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidSessionId));
                }
            }
            drop(sessions);
            let stream = launch_worker_vm(&config, &id, &launch, &state)?;
            Ok(Box::new(NativeWorkerSession {
                id,
                stream: Arc::new(Mutex::new(stream)),
                events: None,
                state,
                sessions: Arc::clone(&self.sessions),
                grace: DEFAULT_STOP_GRACE,
            }) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move {
            let state = lock(&self.sessions, &id)?.get(&id).cloned();
            let report = match state {
                Some(state) => stop_worker_state(&state, &id, DEFAULT_STOP_GRACE)?,
                None => empty_worker_report(id.clone(), ScratchUsage::NotMeasured),
            };
            if clean(&report) {
                let _removed = lock(&self.sessions, &id)?.remove(&id);
            }
            Ok(report)
        })
    }

    fn force_stop(&self, id: &MicroVmSessionId) -> Result<()> {
        let state = lock(&self.sessions, id)?
            .get(id)
            .cloned()
            .ok_or_else(|| failed(MicroVmStage::Stop, id))?;
        let backend = lock(&state, id)?
            .backend
            .as_ref()
            .cloned()
            .ok_or_else(|| failed(MicroVmStage::Stop, id))?;
        backend.stop(DEFAULT_STOP_GRACE).map(|_| ())
    }
}

fn launch_worker_vm(
    config: &WorkerVmConfig,
    id: &MicroVmSessionId,
    launch: &ContainedVmLaunch,
    state: &Arc<Mutex<WorkerVmState>>,
) -> Result<Box<dyn VmStream>> {
    validate_worker_mount(launch.directory(), launch.worktree(), launch.common(), launch.fence())?;
    let scratch = ScratchLayer::create(
        id,
        &config.scratch_root,
        &BaseImage::new(config.artifacts.base_disk.clone(), config.artifacts.base_disk_sha256),
        ScratchQuota::new(config.limits.scratch_bytes)?,
    )?;
    let scratch_path = scratch.scratch_path();
    let scratch_for_plan = scratch.clone();
    lock(state, id)?.scratch = Some(scratch);
    #[cfg(target_os = "macos")]
    let launch_started = Instant::now();
    let plan = config.artifacts.fresh_device_plan(
        DevicePlanRequest {
            session_id: id.clone(),
            architecture: config.architecture,
            scratch_disk: scratch_path,
            share: launch.worktree().to_path_buf(),
            resources: GuestResources {
                vcpus: config.limits.vcpus,
                memory_bytes: config.limits.memory_bytes,
                scratch_bytes: config.limits.scratch_bytes,
            },
            held_share: Some(launch.directory()),
            restored_source: None,
            fresh_scratch: None,
            read_only_share: false,
        },
        &scratch_for_plan,
    )?;
    lock(state, id)?.attempted_launch = true;
    #[cfg(target_os = "linux")]
    let backend = {
        let directory = config
            .artifacts
            .sidecar_directory
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        let sidecars = super::linux::LinuxSidecars::resolve_with_owner_policy(
            directory,
            config.architecture,
            config.artifacts.sidecar_owner_policy,
        )?;
        super::backend::start_linux(&plan, &sidecars, &config.artifacts.runtime_directory)?
    };
    #[cfg(target_os = "macos")]
    let backend = super::backend::start_macos(&plan, launch_started)?;
    let backend = Arc::new(backend);
    lock(state, id)?.backend = Some(Arc::clone(&backend));
    connect_worker_stream(&backend, id)
}

pub fn validate_worker_mount(
    directory: &std::fs::File,
    worktree: &Path,
    common: &Path,
    fence: u64,
) -> Result<()> {
    let held = directory
        .metadata()
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let current = std::fs::symlink_metadata(worktree)
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let git_marker = std::fs::symlink_metadata(worktree.join(LINKED_WORKTREE_GIT_MARKER))
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    if !held.is_dir()
        || !current.is_dir()
        || current.file_type().is_symlink()
        || !git_marker.is_file()
        || git_marker.file_type().is_symlink()
        || held.dev() != current.dev()
        || held.ino() != current.ino()
        || worktree == common
        || fence == 0
    {
        return Err(refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
    }
    scan_held_tree(directory, held.dev(), MicroVmStage::Mount)?;
    Ok(())
}

pub fn validate_preview_snapshot_mount(directory: &std::fs::File, snapshot: &Path) -> Result<()> {
    let held = directory
        .metadata()
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let current = std::fs::symlink_metadata(snapshot)
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    if !held.is_dir()
        || !current.is_dir()
        || current.file_type().is_symlink()
        || held.dev() != current.dev()
        || held.ino() != current.ino()
    {
        return Err(refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
    }
    scan_held_tree(directory, held.dev(), MicroVmStage::Mount)?;
    Ok(())
}

pub fn connect_worker_stream(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
) -> Result<Box<dyn VmStream>> {
    connect_guest_stream(backend, id, TASK_CONNECT_WAIT)
}

#[cfg(feature = "test-support")]
pub fn connect_worker_stream_with_wait_for_test(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
    wait: Duration,
) -> Result<Box<dyn VmStream>> {
    connect_guest_stream(backend, id, wait)
}

pub fn connect_session_stream(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
) -> Result<Box<dyn VmStream>> {
    connect_guest_stream(backend, id, SESSION_CONNECT_WAIT)
}

fn connect_guest_stream(
    backend: &BackendHandle,
    _id: &MicroVmSessionId,
    wait: Duration,
) -> Result<Box<dyn VmStream>> {
    let started = Instant::now();
    loop {
        match backend.connect_vsock(RELAY_PORT) {
            Ok(stream) => return Ok(stream),
            Err(error @ Error::MicroVmFailed { stage: MicroVmStage::Stream, .. }) => {
                if started.elapsed() >= wait {
                    return Err(error);
                }
                std::thread::sleep(TASK_CONNECT_POLL);
            }
            Err(error) => return Err(error),
        }
    }
}

fn empty_worker_report(id: MicroVmSessionId, scratch_usage: ScratchUsage) -> TeardownReport {
    TeardownReport {
        session_id: id,
        scratch_usage,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

fn scratch_usage(usage: Result<u64>) -> ScratchUsage {
    match usage {
        Ok(bytes) => ScratchUsage::Measured(bytes),
        Err(_) => ScratchUsage::Unavailable,
    }
}

fn stop_worker_state(
    state: &Arc<Mutex<WorkerVmState>>,
    id: &MicroVmSessionId,
    grace: Duration,
) -> Result<TeardownReport> {
    #[cfg(target_os = "macos")]
    {
        stop_worker_state_with_cleanup(state, id, grace, super::backend::stop_failed_macos_boot)
    }
    #[cfg(not(target_os = "macos"))]
    {
        stop_worker_state_with_cleanup(state, id, grace)
    }
}

fn stop_worker_state_with_cleanup(
    state: &Arc<Mutex<WorkerVmState>>,
    id: &MicroVmSessionId,
    grace: Duration,
    #[cfg(target_os = "macos")] cleanup: impl Fn(&MicroVmSessionId) -> Result<bool>,
) -> Result<TeardownReport> {
    let (backend, guest_residue, attempted_launch) = {
        let state = lock(state, id)?;
        if state.cleaned {
            return report_result(empty_worker_report(id.clone(), state.scratch_usage));
        }
        (state.backend.as_ref().cloned(), state.guest_residue, state.attempted_launch)
    };
    #[cfg(not(target_os = "macos"))]
    if attempted_launch && backend.is_none() {
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![residue_item(ResidueKind::VmProcess, id)],
        });
    }
    if let Some(backend) = backend {
        if let Err(error) = stop_backend(&backend, grace) {
            if guest_residue {
                return Err(Error::MicroVmTeardown {
                    session_id: id.clone(),
                    residue: vec![residue_item(ResidueKind::VmProcess, id)],
                });
            }
            return Err(error);
        }
        lock(state, id)?.backend = None;
    }
    #[cfg(target_os = "macos")]
    if attempted_launch {
        cleanup(id).map_err(|_| Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::VmProcess, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        })?;
    }
    let scratch = { lock(state, id)?.scratch.take() };
    let mut residue = Vec::new();
    let mut overlay_removed = true;
    if let Some(scratch) = scratch {
        let usage = scratch_usage(scratch.used_bytes());
        lock(state, id)?.scratch_usage = usage;
        let discarded = scratch.discard()?;
        overlay_removed = discarded.is_empty();
        residue.extend(discarded);
    }
    if !overlay_removed {
        return Err(Error::MicroVmTeardown { session_id: id.clone(), residue });
    }
    lock(state, id)?.cleaned = true;
    let mut report = empty_worker_report(id.clone(), lock(state, id)?.scratch_usage);
    report.residue = residue;
    report_result(report)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stop_failed_worker_launch_for_test(scratch: ScratchLayer) -> Result<TeardownReport> {
    let id = scratch.session_id().clone();
    let state = Arc::new(Mutex::new(WorkerVmState {
        backend: None,
        scratch: Some(scratch),
        scratch_usage: ScratchUsage::NotMeasured,
        attempted_launch: true,
        cleaned: false,
        guest_residue: false,
    }));
    stop_worker_state(&state, &id, DEFAULT_STOP_GRACE)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stop_worker_with_backend_for_test(
    id: &MicroVmSessionId,
    backend: BackendHandle,
    cleanup_fails: bool,
) -> (bool, Result<TeardownReport>) {
    let state = Arc::new(Mutex::new(WorkerVmState {
        backend: Some(Arc::new(backend)),
        scratch: None,
        scratch_usage: ScratchUsage::NotMeasured,
        attempted_launch: true,
        cleaned: false,
        guest_residue: false,
    }));
    let called = AtomicBool::new(false);
    let result = stop_worker_state_with_cleanup(&state, id, DEFAULT_STOP_GRACE, |session_id| {
        called.store(true, Ordering::SeqCst);
        if cleanup_fails {
            Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stop,
                session_id: session_id.clone(),
                cause: None,
            })
        } else {
            Ok(true)
        }
    });
    (called.load(Ordering::SeqCst), result)
}

#[derive(Clone, Copy)]
pub struct ResourceLimits {
    vcpus: u8,
    memory_bytes: u64,
    scratch_bytes: u64,
    output_bytes: u64,
    runtime: Duration,
}

impl ResourceLimits {
    pub fn vcpus(&self) -> u8 {
        self.vcpus
    }

    pub fn memory_bytes(&self) -> u64 {
        self.memory_bytes
    }

    pub fn scratch_bytes(&self) -> u64 {
        self.scratch_bytes
    }

    pub fn runtime(&self) -> Duration {
        self.runtime
    }

    pub fn new(
        vcpus: u8,
        memory_bytes: u64,
        scratch_bytes: u64,
        output_bytes: u64,
        runtime: Duration,
    ) -> Result<Self> {
        if !(MIN_VCPUS..=MAX_VCPUS).contains(&vcpus)
            || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&memory_bytes)
            || !(MIN_LIMIT..=MAX_SCRATCH_BYTES).contains(&scratch_bytes)
            || !(MIN_LIMIT..=MAX_OUTPUT_BYTES).contains(&output_bytes)
            || runtime.is_zero()
            || runtime > MAX_RUNTIME
        {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        Ok(Self { vcpus, memory_bytes, scratch_bytes, output_bytes, runtime })
    }
}

pub fn cli_ack_timeout(
    bundle: Option<&crate::conflict_delivery::ConflictBundleFile>,
    runtime: Duration,
) -> Result<Duration> {
    let transfer = match bundle {
        Some(bundle) => {
            let bytes = u64::try_from(bundle.bytes).map_err(|_| {
                refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol)
            })?;
            Duration::from_secs(
                bytes.div_ceil(crate::conflict_delivery::BUNDLE_SNAPSHOT_BYTES_PER_SECOND),
            )
        }
        None => Duration::ZERO,
    };
    let timeout = CLI_ACK_DEADLINE
        .checked_add(transfer)
        .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol))?;
    Ok(timeout.min(runtime))
}

#[derive(Clone)]
pub struct SessionArtifacts {
    manifest: PathBuf,
    manifest_bytes: u64,
    kernel: PathBuf,
    kernel_sha256: [u8; SHA256_BYTES],
    kernel_bytes: u64,
    base_disk: PathBuf,
    base_disk_sha256: [u8; SHA256_BYTES],
    base_disk_bytes: u64,
    sidecar_directory: Option<PathBuf>,
    sidecar_digest: Option<String>,
    #[cfg(target_os = "linux")]
    sidecar_owner_policy: super::linux::SidecarOwnerPolicy,
    runtime_directory: PathBuf,
    layers: Vec<GuestLayerDisk>,
    user_layer: Option<UserLayerAttachment>,
    _base_view_lease: Option<Arc<dyn std::any::Any + Send + Sync>>,
    _artifact_leases: Vec<Arc<dyn std::any::Any + Send + Sync>>,
}

type BaseViewLease = Arc<dyn std::any::Any + Send + Sync>;

static HELD_BASE_VIEW_LEASES: OnceLock<Mutex<BTreeMap<String, BaseViewLease>>> = OnceLock::new();

pub(super) fn retain_base_view_lease(id: &MicroVmSessionId, lease: Option<BaseViewLease>) {
    if let Some(lease) = lease {
        let leases = HELD_BASE_VIEW_LEASES.get_or_init(|| Mutex::new(BTreeMap::new()));
        let mut leases = match leases.lock() {
            Ok(leases) => leases,
            Err(poisoned) => poisoned.into_inner(),
        };
        leases.insert(id.as_str().to_owned(), lease);
    }
}

pub(super) fn release_base_view_lease(id: &MicroVmSessionId) {
    if let Some(leases) = HELD_BASE_VIEW_LEASES.get() {
        let mut leases = match leases.lock() {
            Ok(leases) => leases,
            Err(poisoned) => poisoned.into_inner(),
        };
        leases.remove(id.as_str());
    }
}

#[cfg(target_os = "linux")]
pub(super) fn base_view_lease_held(id: &MicroVmSessionId) -> bool {
    let Some(leases) = HELD_BASE_VIEW_LEASES.get() else {
        return false;
    };
    let leases = match leases.lock() {
        Ok(leases) => leases,
        Err(poisoned) => poisoned.into_inner(),
    };
    leases.contains_key(id.as_str())
}

const USER_LAYER_DISK_NAME: &str = "user";

pub struct SessionArtifactFiles {
    pub manifest: PathBuf,
    pub manifest_bytes: u64,
    pub kernel: PathBuf,
    pub kernel_sha256: [u8; SHA256_BYTES],
    pub kernel_bytes: u64,
    pub base_disk: PathBuf,
    pub base_disk_sha256: [u8; SHA256_BYTES],
    pub base_disk_bytes: u64,
}

pub struct DevicePlanRequest<'a> {
    pub session_id: MicroVmSessionId,
    pub architecture: shared_types::microvm::GuestArchitecture,
    pub scratch_disk: PathBuf,
    pub share: PathBuf,
    pub resources: GuestResources,
    pub held_share: Option<&'a std::fs::File>,
    pub restored_source: Option<&'a std::fs::File>,
    pub fresh_scratch: Option<&'a ScratchLayer>,
    pub read_only_share: bool,
}

impl SessionArtifacts {
    #[cfg(all(target_os = "linux", feature = "test-support"))]
    pub fn with_trusted_sidecar_owner_for_test(
        mut self,
        owner_policy: super::linux::SidecarOwnerPolicy,
    ) -> Self {
        self.sidecar_owner_policy = owner_policy;
        self
    }

    pub fn with_user_layer(mut self, user_layer: Option<UserLayerAttachment>) -> Self {
        self.user_layer = user_layer;
        self
    }

    pub fn with_layers(mut self, layers: Vec<GuestLayerDisk>) -> Self {
        self.layers = layers;
        self.user_layer = None;
        self
    }

    pub fn with_base_view_lease(mut self, lease: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self._base_view_lease = Some(lease);
        self
    }

    pub fn release_base_view_lease(&mut self) {
        self._base_view_lease = None;
    }

    fn base_view_lease(&self) -> Option<BaseViewLease> {
        self._base_view_lease.clone()
    }

    pub fn with_artifact_lease(mut self, lease: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self._artifact_leases.push(lease);
        self
    }

    pub(crate) fn preview_base_image(&self) -> BaseImage {
        BaseImage::new(self.base_disk.clone(), self.base_disk_sha256)
    }

    fn guest_artifacts(&self, scratch_disk: PathBuf) -> GuestArtifacts {
        GuestArtifacts {
            kernel: self.kernel.clone(),
            kernel_sha256: self.kernel_sha256,
            kernel_bytes: self.kernel_bytes,
            base_disk: self.base_disk.clone(),
            base_disk_sha256: self.base_disk_sha256,
            base_disk_bytes: self.base_disk_bytes,
            scratch_disk,
        }
    }

    pub fn fresh_device_plan<'a>(
        &self,
        mut request: DevicePlanRequest<'a>,
        scratch: &'a ScratchLayer,
    ) -> Result<DevicePlan> {
        if request.restored_source.is_some() {
            return Err(failed(MicroVmStage::Preflight, &request.session_id));
        }
        request.fresh_scratch = Some(scratch);
        self.device_plan(request)
    }

    pub fn device_plan(&self, request: DevicePlanRequest<'_>) -> Result<DevicePlan> {
        let DevicePlanRequest {
            session_id,
            architecture,
            scratch_disk,
            share,
            resources,
            held_share,
            restored_source,
            fresh_scratch,
            read_only_share,
        } = request;
        let mut spec = BackendSpec::new(
            session_id,
            architecture,
            self.guest_artifacts(scratch_disk),
            share,
            resources,
        )?
        .with_layers(self.layers.clone())?;
        if read_only_share {
            spec = spec.read_only_share();
        }
        match (held_share, restored_source) {
            (Some(share), Some(source)) => {
                DevicePlan::from_spec_with_restored_source(&spec, share, source)
            }
            (Some(share), None) => match fresh_scratch {
                Some(scratch) => DevicePlan::from_spec_with_fresh_scratch(&spec, share, scratch),
                None => DevicePlan::from_spec_with_share(&spec, share),
            },
            (None, None) => DevicePlan::from_spec(&spec),
            (None, Some(_)) => Err(failed(MicroVmStage::Preflight, spec.session_id())),
        }
    }

    pub(crate) fn image_digest(&self) -> [u8; SHA256_BYTES] {
        self.base_disk_sha256
    }

    #[cfg(target_os = "linux")]
    pub fn sidecar_directory(&self) -> Option<&Path> {
        self.sidecar_directory.as_deref()
    }

    #[cfg(target_os = "linux")]
    pub fn runtime_directory(&self) -> &Path {
        &self.runtime_directory
    }

    pub fn new(
        files: SessionArtifactFiles,
        sidecar: Option<(PathBuf, String)>,
        runtime_directory: PathBuf,
    ) -> Result<Self> {
        let SessionArtifactFiles {
            manifest,
            manifest_bytes,
            kernel,
            kernel_sha256,
            kernel_bytes,
            base_disk,
            base_disk_sha256,
            base_disk_bytes,
        } = files;
        let (sidecar_directory, sidecar_digest) = match sidecar {
            Some((path, digest)) => (Some(path), Some(digest)),
            None => (None, None),
        };
        if !manifest.is_absolute()
            || !(1..=MAX_MANIFEST_BYTES).contains(&manifest_bytes)
            || !(1..=MAX_KERNEL_BYTES).contains(&kernel_bytes)
            || !(1..=MAX_BASE_BYTES).contains(&base_disk_bytes)
            || !kernel.is_absolute()
            || !base_disk.is_absolute()
            || !runtime_directory.is_absolute()
            || sidecar_directory.as_ref().is_some_and(|path| !path.is_absolute())
            || sidecar_digest.as_ref().is_some_and(|digest| {
                digest.len() != super::protocol::MANIFEST_DIGEST_HEX_BYTES
                    || !digest
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            })
        {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        Ok(Self {
            manifest,
            manifest_bytes,
            kernel,
            kernel_sha256,
            kernel_bytes,
            base_disk,
            base_disk_sha256,
            base_disk_bytes,
            sidecar_directory,
            sidecar_digest,
            #[cfg(target_os = "linux")]
            sidecar_owner_policy: super::linux::SidecarOwnerPolicy::root(),
            runtime_directory,
            layers: Vec::new(),
            user_layer: None,
            _base_view_lease: None,
            _artifact_leases: Vec::new(),
        })
    }

    pub fn verify(
        &self,
        architecture: shared_types::microvm::GuestArchitecture,
        manifest_digest: &str,
    ) -> Result<()> {
        if let Some(attachment) = &self.user_layer {
            attachment
                .validate()
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
            let disk =
                self.layers.iter().find(|layer| layer.name == USER_LAYER_DISK_NAME).ok_or_else(
                    || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
                )?;
            let digest = disk.sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
            if digest != attachment.sha256 {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
            }
        }
        verify_session_artifacts(self, architecture, manifest_digest)
    }
}

#[derive(Clone)]
pub struct SelectedCliProfile {
    cli: String,
    payload: Vec<u8>,
}

impl SelectedCliProfile {
    pub fn new(cli: String, mut payload: Vec<u8>) -> Result<Self> {
        if cli.is_empty()
            || cli.len() > MAX_CLI_ID_BYTES
            || !cli
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            || payload.is_empty()
            || payload.len()
                > FrameLimits::default().max_payload_bytes()
                    - CONTROL_PROFILE_INSTALL.len()
                    - MAX_CLI_ID_BYTES
                    - 1
        {
            payload.fill(0);
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(Self { cli, payload })
    }

    pub fn cli(&self) -> &str {
        &self.cli
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    fn install_payload(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(
            CONTROL_PROFILE_INSTALL.len() + 1 + self.cli.len() + self.payload.len(),
        );
        bytes.extend_from_slice(CONTROL_PROFILE_INSTALL);
        bytes.push(self.cli.len() as u8);
        bytes.extend_from_slice(self.cli.as_bytes());
        bytes.extend_from_slice(&self.payload);
        bytes
    }
}

impl Drop for SelectedCliProfile {
    fn drop(&mut self) {
        self.payload.fill(0);
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        std::hint::black_box(&self.payload);
    }
}

pub struct SessionSpec {
    description: SessionDescription,
    fence: RepositoryLeaseFence,
    worktree: AgentWorktreeIdentity,
    active_checkout: PathBuf,
    artifacts: SessionArtifacts,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
    physical_scratch_bytes: u64,
    egress_revision: u64,
    egress_account_id: Option<shared_types::account_registry::AccountId>,
    network_policy: Option<(Vec<String>, Vec<String>)>,
    selected_cli_profile: Option<SelectedCliProfile>,
    restored_environment: Option<(Arc<AgentEnvironmentCache>, SelectedAgentEnvironmentSnapshot)>,
    restored_source: Option<std::fs::File>,
    launch_fence: Option<Arc<dyn crate::RunStartFence>>,
}

#[derive(Clone)]
pub struct SessionCapacity {
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
}

impl SessionCapacity {
    pub fn new(scratch_root: ScratchRoot, limits: ResourceLimits) -> Self {
        Self { scratch_root, limits }
    }
}

impl SessionSpec {
    pub fn new(
        description: SessionDescription,
        fence: RepositoryLeaseFence,
        worktree: AgentWorktreeIdentity,
        active_checkout: PathBuf,
        artifacts: SessionArtifacts,
        capacity: SessionCapacity,
        egress_revision: u64,
    ) -> Result<Self> {
        if description.isolation() != IsolationClass::MicroVm
            || description.state != MicroVmState::Preparing
            || egress_revision == 0
            || worktree.canonical_path == active_checkout
            || !active_checkout.is_absolute()
        {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
        }
        Ok(Self {
            description,
            fence,
            worktree,
            active_checkout,
            artifacts,
            scratch_root: capacity.scratch_root,
            limits: capacity.limits,
            physical_scratch_bytes: capacity.limits.scratch_bytes,
            egress_revision,
            egress_account_id: None,
            network_policy: None,
            selected_cli_profile: None,
            restored_environment: None,
            restored_source: None,
            launch_fence: None,
        })
    }

    pub fn with_selected_cli_profile(mut self, profile: SelectedCliProfile) -> Self {
        self.selected_cli_profile = Some(profile);
        self
    }

    pub fn with_launch_fence(mut self, fence: Arc<dyn crate::RunStartFence>) -> Self {
        self.launch_fence = Some(fence);
        self
    }

    fn with_restored_environment(
        mut self,
        cache: Arc<AgentEnvironmentCache>,
        selected: SelectedAgentEnvironmentSnapshot,
    ) -> Self {
        self.restored_environment = Some((cache, selected));
        self
    }

    fn device_plan(
        &self,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
        restored_source: Option<&std::fs::File>,
    ) -> Result<DevicePlan> {
        self.artifacts.device_plan(DevicePlanRequest {
            session_id: self.description.session_id.clone(),
            architecture: self.description.architecture,
            scratch_disk: scratch.scratch_path(),
            share: self.worktree.canonical_path.clone(),
            resources: GuestResources {
                vcpus: self.limits.vcpus,
                memory_bytes: self.limits.memory_bytes,
                scratch_bytes: self.physical_scratch_bytes,
            },
            held_share: Some(share.directory()?),
            restored_source,
            fresh_scratch: Some(scratch),
            read_only_share: false,
        })
    }

    fn prepare_device_plan(
        &mut self,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<DevicePlan> {
        match self.device_plan(share, scratch, self.restored_source.as_ref()) {
            Err(Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable })
                if self.restored_source.is_some() =>
            {
                scratch.reset_environment()?;
                self.restored_source = None;
                self.restored_environment = None;
                self.device_plan(share, scratch, None)
            }
            result => result,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn prepare_device_plan_for_test(
        &mut self,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<DevicePlan> {
        self.prepare_device_plan(share, scratch)
    }

    pub fn with_egress_account_id(
        mut self,
        account_id: Option<shared_types::account_registry::AccountId>,
    ) -> Self {
        self.egress_account_id = account_id;
        self
    }

    pub fn with_network_policy(
        mut self,
        setup_hosts: Vec<String>,
        agent_hosts: Vec<String>,
    ) -> Self {
        self.network_policy = Some((setup_hosts, agent_hosts));
        self
    }

    pub fn description(&self) -> &SessionDescription {
        &self.description
    }

    pub fn worktree_path(&self) -> &Path {
        &self.worktree.canonical_path
    }
}

pub trait SessionBackend: Send + Sync {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()>;
    fn verify_host(&self, spec: &SessionSpec) -> Result<()>;
    fn verify_sandbox(&self, spec: &SessionSpec) -> Result<()>;
    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle>;
    fn recover(&self, record: &MicroVmRecord, attempt: RunAttempt) -> Result<TeardownReport>;
}

pub trait SessionRecords: Send + Sync {
    fn preparing(&self, record: NewMicroVmRecord) -> SessionFuture<()>;
    fn transition(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> SessionFuture<()>;
    fn process_identity(&self, id: MicroVmSessionId, identity: String) -> SessionFuture<()>;
    fn process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> SessionFuture<()>;
    fn profile_revoked(&self, id: MicroVmSessionId) -> SessionFuture<()>;
    fn residue(&self, id: MicroVmSessionId, items: Vec<TeardownResidue>) -> SessionFuture<()>;
    fn record(&self, id: MicroVmSessionId) -> SessionFuture<Option<MicroVmRecord>>;
    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>>;
}

pub struct SqlSessionRecords {
    store: Arc<SqlStore>,
}

impl SqlSessionRecords {
    pub fn new(store: Arc<SqlStore>) -> Self {
        Self { store }
    }
}

impl SessionRecords for SqlSessionRecords {
    fn preparing(&self, record: NewMicroVmRecord) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_preparing(record).await })
    }

    fn transition(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.transition_microvm_state(id, expected, next).await })
    }

    fn process_identity(&self, id: MicroVmSessionId, identity: String) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_process_identity(id, identity).await })
    }

    fn process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            store.record_microvm_process_exited(id, expected_identity, stopped_identity).await
        })
    }

    fn profile_revoked(&self, id: MicroVmSessionId) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_profile_revoked(id).await })
    }

    fn residue(&self, id: MicroVmSessionId, items: Vec<TeardownResidue>) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_residue(id, items).await })
    }

    fn record(&self, id: MicroVmSessionId) -> SessionFuture<Option<MicroVmRecord>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.get_microvm_record(id).await })
    }

    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.list_unsettled_microvms().await })
    }
}

pub trait SessionGateway: Send + Sync {
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>>;
    fn bind_run(&self, _session: &MicroVmSessionId, _run_id: AgentRunId) -> Result<()> {
        Ok(())
    }
    fn revoke(&self, session: &MicroVmSessionId) -> Result<()>;
    fn switch_policy(
        &self,
        _session: &MicroVmSessionId,
        _repository_id: &str,
        _setup_hosts: &[String],
        _agent_hosts: &[String],
        _credentials_enabled: bool,
    ) -> Result<()> {
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    }
    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_>;
}

pub type GatewayFuture<'a> =
    Pin<Box<dyn Future<Output = Result<GatewayEgressOutcome>> + Send + 'a>>;

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum GatewayEgressMethod {
    Get,
    Post,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayEgressRequest {
    pub capability: Vec<u8>,
    pub url: String,
    pub method: GatewayEgressMethod,
    pub account_id: String,
    pub body: Vec<u8>,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
}

pub struct GatewayEgressResponse {
    pub status: u16,
    pub body: GatewayEgressBody,
}

pub enum GatewayEgressBody {
    Complete(Vec<u8>),
    Streaming(mpsc::Receiver<Result<Option<Vec<u8>>>>),
    Chunked(mpsc::Receiver<Result<Option<Vec<u8>>>>),
    WebSocket {
        accept: String,
        sender: mpsc::Sender<Vec<u8>>,
        receiver: mpsc::Receiver<Result<Option<Vec<u8>>>>,
    },
}

pub enum GatewayEgressVerdict {
    Allowed { status: u16, elapsed_ms: u64 },
    Denied(EgressDenyReason),
}

pub struct GatewayEgressDecision {
    pub host: EgressHost,
    pub verdict: GatewayEgressVerdict,
}

pub struct GatewayEgressOutcome {
    pub decisions: Vec<GatewayEgressDecision>,
    pub response: Result<GatewayEgressResponse>,
}

pub trait SessionClock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemSessionClock;

impl SessionClock for SystemSessionClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

pub trait GuestTransport: Send + Sync {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake>;
    fn send(&self, frame: GuestFrame) -> Result<()>;
    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame>;
    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame>;
    fn abort_exchange(&self) -> Result<()> {
        Ok(())
    }
    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>>;
    fn close_stdin(&self, sequence: u64) -> Result<()>;
    fn close(&self, id: &MicroVmSessionId) -> Result<()>;
    fn open_mcp(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>>;
    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()>;
}

type WorktreeRevalidator = dyn Fn(&WorktreeShare) -> Result<()> + Send + Sync;

#[derive(Clone)]
pub struct SessionServices {
    backend: Arc<dyn SessionBackend>,
    records: Arc<dyn SessionRecords>,
    gateway: Arc<dyn SessionGateway>,
    transport: Arc<dyn GuestTransport>,
    transport_factory: Option<Arc<dyn Fn() -> Arc<dyn GuestTransport> + Send + Sync>>,
    clock: Arc<dyn SessionClock>,
    worktree_revalidator: Arc<WorktreeRevalidator>,
}

impl SessionServices {
    pub fn new(
        backend: Arc<dyn SessionBackend>,
        records: Arc<dyn SessionRecords>,
        gateway: Arc<dyn SessionGateway>,
        transport: Arc<dyn GuestTransport>,
        clock: Arc<dyn SessionClock>,
    ) -> Self {
        Self {
            backend,
            records,
            gateway,
            transport,
            transport_factory: None,
            clock,
            worktree_revalidator: Arc::new(WorktreeShare::revalidate),
        }
    }

    pub fn with_transport_factory(
        mut self,
        factory: Arc<dyn Fn() -> Arc<dyn GuestTransport> + Send + Sync>,
    ) -> Self {
        self.transport_factory = Some(factory);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_worktree_revalidator_for_test(
        mut self,
        revalidator: Arc<WorktreeRevalidator>,
    ) -> Self {
        self.worktree_revalidator = revalidator;
        self
    }

    fn for_session(mut self) -> Self {
        if let Some(factory) = &self.transport_factory {
            self.transport = factory();
        }
        self
    }
}

pub struct McpHostChannel {
    peer_session_id: MicroVmSessionId,
    peer_run_id: AgentRunId,
    peer_nonce: [u8; HOST_NONCE_BYTES],
    reader: Arc<Mutex<McpReader>>,
    read_gate: tokio::sync::Mutex<()>,
    writer: Arc<Mutex<Box<dyn VmStream>>>,
    closer: Mutex<Box<dyn VmStream>>,
    stopping: Arc<AtomicBool>,
    relay_traffic: watch::Sender<Option<tokio::time::Instant>>,
}

struct McpReader {
    stream: Box<dyn VmStream>,
    pending: VecDeque<u8>,
}

impl McpHostChannel {
    #[cfg(feature = "test-support")]
    pub fn for_test(run_id: AgentRunId, relay_bytes: Vec<u8>) -> Result<Self> {
        let stream = Box::new(io::Cursor::new(relay_bytes)) as Box<dyn VmStream>;
        Self::for_test_stream(run_id, stream, Arc::new(AtomicBool::new(false)))
    }

    #[cfg(feature = "test-support")]
    pub fn for_test_stream(
        run_id: AgentRunId,
        stream: Box<dyn VmStream>,
        stopping: Arc<AtomicBool>,
    ) -> Result<Self> {
        let peer_session_id = MicroVmSessionId::try_from(run_id.to_hex())?;
        let writer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &peer_session_id))?;
        let closer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &peer_session_id))?;
        Ok(Self {
            peer_session_id,
            peer_run_id: run_id,
            peer_nonce: [0; HOST_NONCE_BYTES],
            reader: Arc::new(Mutex::new(McpReader { stream, pending: VecDeque::new() })),
            read_gate: tokio::sync::Mutex::new(()),
            writer: Arc::new(Mutex::new(writer)),
            closer: Mutex::new(closer),
            stopping,
            relay_traffic: watch::channel(None).0,
        })
    }

    pub fn peer_session_id(&self) -> &MicroVmSessionId {
        &self.peer_session_id
    }

    pub fn peer_run_id(&self) -> AgentRunId {
        self.peer_run_id
    }

    pub fn peer_nonce(&self) -> [u8; HOST_NONCE_BYTES] {
        self.peer_nonce
    }

    pub fn report_relay_traffic(
        mut self,
        traffic: watch::Sender<Option<tokio::time::Instant>>,
    ) -> Self {
        self.relay_traffic = traffic;
        self
    }

    pub async fn write(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() || bytes.len() > FrameLimits::default().max_payload_bytes() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let payload = bytes.to_vec();
        let stream = Arc::clone(&self.writer);
        let id = self.peer_session_id.clone();
        tokio::task::spawn_blocking(move || {
            stream
                .lock()
                .map_err(|_| failed(MicroVmStage::Stream, &id))?
                .write_all(&payload)
                .map_err(|_| failed(MicroVmStage::Stream, &id))
        })
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))?
    }

    pub fn shutdown(&self) -> Result<()> {
        self.closer
            .lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))?
            .shutdown_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))
    }

    pub async fn read(&self, max_bytes: usize) -> Result<Vec<u8>> {
        if max_bytes == 0 || max_bytes > FrameLimits::default().max_payload_bytes() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let _read_gate = self.read_gate.lock().await;
        loop {
            if self.stopping.load(Ordering::Acquire) {
                return Err(failed(MicroVmStage::Stream, &self.peer_session_id));
            }
            let stream = Arc::clone(&self.reader);
            let id = self.peer_session_id.clone();
            let ready = tokio::task::spawn_blocking(move || {
                let mut reader = stream.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
                if !reader.pending.is_empty() {
                    return Ok(true);
                }
                let mut bytes = vec![0_u8; max_bytes];
                match reader.stream.read(&mut bytes) {
                    Ok(count) => {
                        bytes.truncate(count);
                        reader.pending.extend(bytes);
                        Ok(true)
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        Ok(false)
                    }
                    Err(_) => Err(failed(MicroVmStage::Stream, &id)),
                }
            })
            .await
            .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))??;
            if ready {
                let mut reader = self
                    .reader
                    .lock()
                    .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))?;
                let count = max_bytes.min(reader.pending.len());
                if count > 0 {
                    self.relay_traffic.send_if_modified(|attached_at| {
                        attached_at.is_none()
                            && attached_at.replace(tokio::time::Instant::now()).is_none()
                    });
                }
                return Ok(reader.pending.drain(..count).collect());
            }
            tokio::task::yield_now().await;
        }
    }
}

struct SessionInner {
    description: SessionDescription,
    repository_id: String,
    fence: RepositoryLeaseFence,
    worktree_path: PathBuf,
    limits: ResourceLimits,
    backend: Arc<BackendHandle>,
    artifacts: Mutex<Option<SessionArtifacts>>,
    share: Mutex<Option<Arc<WorktreeShare>>>,
    scratch: Mutex<Option<ScratchLayer>>,
    services: SessionServices,
    runtime: tokio::runtime::Handle,
    nonce: [u8; HOST_NONCE_BYTES],
    egress_revision: u64,
    validator: Mutex<GuestFrameValidator>,
    event_tx: mpsc::Sender<SessionEvent>,
    socket_stalled_slot: Mutex<Option<mpsc::OwnedPermit<SessionEvent>>>,
    flow_limit_slots: Mutex<Vec<mpsc::OwnedPermit<SessionEvent>>>,
    exit_slot: Mutex<Option<mpsc::OwnedPermit<SessionEvent>>>,
    sequence: AtomicU64,
    output_bytes: AtomicU64,
    stdin_closed: AtomicBool,
    stopping: Arc<AtomicBool>,
    terminal_event: AtomicBool,
    event_lock: Mutex<()>,
    egress_send_lock: Mutex<()>,
    exit: Mutex<Option<GuestExit>>,
    first_host_failure: Mutex<Option<HostFailureCause>>,
    diagnostic_failure: Mutex<Option<HostFailureCause>>,
    report: Mutex<Option<TeardownReport>>,
    stop_lock: tokio::sync::Mutex<()>,
    worktree_scan_lock: Arc<tokio::sync::RwLock<()>>,
    traffic_lock: Arc<tokio::sync::Mutex<()>>,
    status_tx: watch::Sender<RunnerLiveness>,
    stopped_tx: watch::Sender<bool>,
    profile_cli: Mutex<Option<String>>,
    guest_mcp_servers: Mutex<BTreeSet<String>>,
}

pub struct MicroVmSession {
    inner: Arc<SessionInner>,
    restored_environment: bool,
}

#[derive(Debug)]
pub struct GuestTaskResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: i32,
}

enum GuestTaskCompletion {
    Exited(GuestTaskResult),
    TimedOut,
}

struct StartupGuard {
    id: MicroVmSessionId,
    services: SessionServices,
    runtime: tokio::runtime::Handle,
    share: Option<WorktreeShare>,
    challenge: Option<super::share::ShareChallenge>,
    scratch: Option<ScratchLayer>,
    backend: Option<Arc<BackendHandle>>,
    profile_cli: Option<String>,
    profile_nonce: Option<[u8; HOST_NONCE_BYTES]>,
    gateway_issued: bool,
    pending: Option<tokio::task::JoinHandle<Result<()>>>,
    base_view_lease: Option<BaseViewLease>,
    armed: bool,
}

impl StartupGuard {
    fn new(
        id: MicroVmSessionId,
        services: SessionServices,
        runtime: tokio::runtime::Handle,
        share: WorktreeShare,
        scratch: ScratchLayer,
        base_view_lease: Option<BaseViewLease>,
    ) -> Self {
        Self {
            id,
            services,
            runtime,
            share: Some(share),
            challenge: None,
            scratch: Some(scratch),
            backend: None,
            profile_cli: None,
            profile_nonce: None,
            gateway_issued: false,
            pending: None,
            base_view_lease,
            armed: true,
        }
    }

    fn scratch_path(&self) -> Result<String> {
        let scratch =
            self.scratch.as_ref().ok_or_else(|| failed(MicroVmStage::Preflight, &self.id))?;
        scratch
            .scratch_path()
            .into_os_string()
            .into_string()
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))
    }

    async fn persist(&mut self, operation: SessionFuture<()>) -> Result<()> {
        self.pending = Some(tokio::spawn(operation));
        let result = self
            .pending
            .as_mut()
            .ok_or_else(|| failed(MicroVmStage::Reconcile, &self.id))?
            .await
            .map_err(|_| failed(MicroVmStage::Reconcile, &self.id))?;
        self.pending = None;
        result
    }

    fn launch(&mut self, spec: &mut SessionSpec) -> Result<Arc<BackendHandle>> {
        let share = self.share.as_ref().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let scratch = self.scratch.as_ref().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let fence = spec.launch_fence.clone();
        let mut launch = || {
            share.revalidate_for_mount()?;
            let backend = Arc::new(self.services.backend.launch(spec, share, scratch)?);
            self.backend = Some(backend);
            share.revalidate_after_mount()
        };
        match fence {
            Some(fence) => fence.publish(&mut launch)?,
            None => launch()?,
        }
        self.backend.clone().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))
    }

    fn finish(mut self) -> Result<(WorktreeShare, ScratchLayer, Arc<BackendHandle>)> {
        if self.challenge.is_some() {
            return Err(failed(MicroVmStage::Mount, &self.id));
        }
        let share = self.share.take().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let scratch = self.scratch.take().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let backend = self.backend.take().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        self.armed = false;
        Ok((share, scratch, backend))
    }

    async fn abort<T>(self, error: Error) -> Result<T> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut guard = self;
        guard.armed = false;
        let id = guard.id.clone();
        let runtime = guard.runtime.clone();
        runtime.spawn(async move {
            let result = guard.settle(false).await;
            let _ = sender.send(result);
        });
        let cleanup = receiver
            .await
            .map_err(|_| failed(MicroVmStage::Reconcile, &id))
            .and_then(|result| result);
        match cleanup {
            Ok(()) => Err(error),
            Err(cleanup) => Err(error.with_cleanup(cleanup)),
        }
    }

    async fn settle(mut self, cancelled: bool) -> Result<()> {
        let pending_error = match self.pending.take() {
            Some(pending) => match pending.await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(_) => Some(failed(MicroVmStage::Reconcile, &self.id)),
            },
            None => None,
        };
        let challenge_error =
            self.challenge.take().and_then(|mut challenge| challenge.remove().err());
        let gateway_error =
            if self.gateway_issued { self.services.gateway.revoke(&self.id).err() } else { None };
        let scratch =
            self.scratch.take().ok_or_else(|| failed(MicroVmStage::Reconcile, &self.id))?;
        let backend = self.backend.take();
        let mut share = self.share.take();
        let (mut state, mut lookup_error) = match self.services.records.unsettled().await {
            Ok(records) => (
                records
                    .into_iter()
                    .find(|record| record.session.session_id == self.id)
                    .map(|record| record.session.state),
                None,
            ),
            Err(error) => (None, Some(error)),
        };
        if state.is_none() {
            match self.services.records.record(self.id.clone()).await {
                Ok(Some(record)) => {
                    state = Some(record.session.state);
                    lookup_error = None;
                }
                Ok(None) => {}
                Err(error) => {
                    lookup_error = Some(match lookup_error {
                        Some(lookup_error) => lookup_error.with_cleanup(error),
                        None => error,
                    });
                }
            }
        }
        let profile_exchange_failed =
            if let (Some(cli), Some(nonce)) = (&self.profile_cli, self.profile_nonce) {
                revoke_profile(
                    &self.services,
                    &self.id,
                    nonce,
                    cli,
                    PROFILE_SEQUENCE + OUTPUT_SEQUENCE_STEP,
                )
                .await
                .is_err()
            } else {
                false
            };
        let settled = match state {
            Some(state) => {
                let mut residue = Vec::new();
                if challenge_error.is_some() {
                    residue.push(residue_step(ResidueKind::Mount, &self.id, "share-challenge"));
                }
                if gateway_error.is_some() {
                    residue.push(residue_step(ResidueKind::Socket, &self.id, GATEWAY_RESIDUE));
                }
                if profile_exchange_failed {
                    residue.push(residue_step(ResidueKind::Socket, &self.id, PROFILE_RESIDUE));
                }
                self.fail_start(scratch, backend.as_ref(), share, state, residue, cancelled).await
            }
            None => {
                let closed = self.services.transport.close(&self.id);
                let stopped = stop_without_record_state(&self.id, backend).await;
                let git_cleanup = if stopped.is_ok() {
                    match share.as_mut() {
                        Some(share) => share.discard_unstarted(),
                        None => Err(failed(MicroVmStage::Reconcile, &self.id)),
                    }
                } else {
                    Err(failed(MicroVmStage::Stop, &self.id))
                };
                let mut residue = vec![
                    residue_item(ResidueKind::Record, &self.id),
                    residue_item(ResidueKind::Overlay, &self.id),
                ];
                if closed.is_err() || gateway_error.is_some() {
                    residue.push(residue_item(ResidueKind::Socket, &self.id));
                }
                if profile_exchange_failed {
                    residue.push(residue_step(ResidueKind::Socket, &self.id, PROFILE_RESIDUE));
                }
                if stopped.is_err() {
                    retain_base_view_lease(&self.id, self.base_view_lease.take());
                    residue.push(residue_item(ResidueKind::VmProcess, &self.id));
                }
                if challenge_error.is_some() {
                    residue.push(residue_item(ResidueKind::Mount, &self.id));
                }
                match self.services.records.residue(self.id.clone(), residue.clone()).await {
                    Ok(()) => {
                        let error = Error::MicroVmTeardown { session_id: self.id.clone(), residue };
                        match lookup_error {
                            Some(lookup_error) => Err(lookup_error.with_cleanup(error)),
                            None => Err(error),
                        }
                    }
                    Err(Error::RecordNotFound { .. }) => {
                        closed?;
                        stopped?;
                        discard_unstarted(scratch)?;
                        git_cleanup?;
                        if let Some(error) = gateway_error {
                            return Err(error);
                        }
                        match lookup_error {
                            Some(error) => Err(error),
                            None => Ok(()),
                        }
                    }
                    Err(error) => {
                        let unresolved =
                            Error::MicroVmTeardown { session_id: self.id.clone(), residue };
                        match lookup_error {
                            Some(lookup_error) => {
                                Err(lookup_error.with_cleanup(error.with_cleanup(unresolved)))
                            }
                            None => Err(error.with_cleanup(unresolved)),
                        }
                    }
                }
            }
        };
        if let Some(error) = challenge_error {
            return Err(error);
        }
        settled?;
        match pending_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for StartupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let cleanup = Self {
            id: self.id.clone(),
            services: self.services.clone(),
            runtime: self.runtime.clone(),
            share: self.share.take(),
            challenge: self.challenge.take(),
            scratch: self.scratch.take(),
            backend: self.backend.take(),
            profile_cli: self.profile_cli.take(),
            profile_nonce: self.profile_nonce.take(),
            gateway_issued: self.gateway_issued,
            pending: self.pending.take(),
            base_view_lease: self.base_view_lease.take(),
            armed: false,
        };
        self.armed = false;
        self.runtime.spawn(async move {
            if let Err(error) = cleanup.settle(true).await {
                eprintln!("microVM startup cleanup failed: {error}");
            }
        });
    }
}

impl MicroVmSession {
    pub async fn start(
        spec: SessionSpec,
        services: SessionServices,
    ) -> Result<(Self, SessionEvents)> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| failed(MicroVmStage::Preflight, &spec.description.session_id))?;
        let preflight_id = spec.description.session_id.clone();
        let preflight_backend = Arc::clone(&services.backend);
        let (mut spec, mut share) = tokio::task::spawn_blocking(move || {
            let mut share =
                WorktreeShare::prepare(&spec.worktree, &spec.active_checkout, spec.fence)?;
            let verified = preflight_backend
                .verify_artifacts(&spec)
                .and_then(|()| preflight_backend.verify_host(&spec))
                .and_then(|()| preflight_backend.verify_sandbox(&spec));
            if let Err(error) = verified {
                return Err(match share.discard_unstarted() {
                    Ok(()) => error,
                    Err(cleanup) => error.with_cleanup(cleanup),
                });
            }
            Ok::<_, Error>((spec, share))
        })
        .await
        .map_err(|_| failed(MicroVmStage::Preflight, &preflight_id))??;
        let scratch = ScratchQuota::new(spec.physical_scratch_bytes).and_then(|quota| {
            ScratchLayer::create(
                &spec.description.session_id,
                &spec.scratch_root,
                &BaseImage::new(spec.artifacts.base_disk.clone(), spec.artifacts.base_disk_sha256),
                quota,
            )
        });
        let scratch = match scratch {
            Ok(scratch) => scratch,
            Err(error) => {
                return Err(match share.discard_unstarted() {
                    Ok(()) => error,
                    Err(cleanup) => error.with_cleanup(cleanup),
                });
            }
        };
        let mut guard = StartupGuard::new(
            spec.description.session_id.clone(),
            services.clone(),
            runtime.clone(),
            share,
            scratch,
            spec.artifacts.base_view_lease(),
        );
        let restored_source = if let Some((cache, selected)) = spec.restored_environment.as_ref() {
            let restored = guard
                .scratch
                .as_ref()
                .ok_or_else(|| failed(MicroVmStage::Preflight, &preflight_id))?
                .restore_environment(cache, selected);
            match restored {
                Ok(restored) => restored,
                Err(error) => return guard.abort(error).await,
            }
        } else {
            None
        };
        if restored_source.is_none() {
            spec.restored_environment = None;
        }
        spec.restored_source = restored_source;
        let scratch_path = guard.scratch_path()?;
        let Ok(worktree_identity) = serde_json::to_string(&spec.worktree) else {
            return guard.abort(failed(MicroVmStage::Preflight, &preflight_id)).await;
        };
        let record = NewMicroVmRecord {
            session: spec.description.clone(),
            run_fence: spec.fence.get(),
            sidecar_digest: spec.artifacts.sidecar_digest.clone(),
            process_identity: format!("{RECORD_IDENTITY_PREFIX}{}", spec.description.session_id),
            scratch_path,
            worktree_identity,
            user_layer: spec.artifacts.user_layer.clone(),
        };
        if let Err(error) = guard.persist(services.records.preparing(record)).await {
            return guard.abort(error).await;
        }
        #[cfg(target_os = "macos")]
        {
            let Ok(backend_identity) = current_process_identity_json() else {
                return guard.abort(failed(MicroVmStage::Boot, &spec.description.session_id)).await;
            };
            let Ok(identity) = serde_json::to_string(&PersistedRecoveryIdentity {
                session_id: spec.description.session_id.as_str().to_owned(),
                run_fence: spec.fence.get(),
                backend: backend_identity,
                backend_exited: false,
            }) else {
                return guard.abort(failed(MicroVmStage::Boot, &spec.description.session_id)).await;
            };
            if let Err(error) = guard
                .persist(
                    services
                        .records
                        .process_identity(spec.description.session_id.clone(), identity),
                )
                .await
            {
                return guard.abort(error).await;
            }
        }
        if let Err(error) = guard
            .persist(services.records.transition(
                spec.description.session_id.clone(),
                MicroVmState::Preparing,
                MicroVmState::Booting,
            ))
            .await
        {
            return guard.abort(error).await;
        }
        let launch_id = spec.description.session_id.clone();
        let launched = tokio::task::spawn_blocking(move || {
            let result = guard.launch(&mut spec);
            (guard, spec, result)
        })
        .await
        .map_err(|_| failed(MicroVmStage::Boot, &launch_id))?;
        let (mut guard, spec, launched) = launched;
        let restored_environment = spec.restored_source.is_some();
        let backend = match launched {
            Ok(backend) => backend,
            Err(error) => return guard.abort(error).await,
        };
        let identity_backend = Arc::clone(&backend);
        let identity =
            match tokio::task::spawn_blocking(move || identity_backend.recovery_identity())
                .await
                .map_err(|_| failed(MicroVmStage::Boot, &spec.description.session_id))
                .and_then(|result| result)
            {
                Ok(identity) => identity,
                Err(error) => return guard.abort(error).await,
            };
        if let Some(identity) = identity {
            let Ok(identity) = serde_json::to_string(&PersistedRecoveryIdentity {
                session_id: spec.description.session_id.as_str().to_owned(),
                run_fence: spec.fence.get(),
                backend: identity,
                backend_exited: false,
            }) else {
                return guard.abort(failed(MicroVmStage::Boot, &spec.description.session_id)).await;
            };
            if let Err(error) = guard
                .persist(
                    services
                        .records
                        .process_identity(spec.description.session_id.clone(), identity),
                )
                .await
            {
                return guard.abort(error).await;
            }
        }
        let mut nonce = [0_u8; HOST_NONCE_BYTES];
        if getrandom::fill(&mut nonce).is_err() {
            return guard
                .abort(failed(MicroVmStage::Handshake, &spec.description.session_id))
                .await;
        }
        let handshake_transport = Arc::clone(&services.transport);
        let handshake_backend = Arc::clone(&backend);
        let handshake_description = spec.description.clone();
        let mount_identity = match guard
            .share
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))
            .and_then(WorktreeShare::mount_identity)
        {
            Ok(identity) => identity,
            Err(error) => return guard.abort(error).await,
        };
        let binding = backend.share_binding();
        guard.challenge = if binding == ShareBinding::GuestAttestation {
            match guard
                .share
                .as_ref()
                .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))
                .and_then(|share| share.challenge(&nonce))
            {
                Ok(challenge) => Some(challenge),
                Err(error) => return guard.abort(error).await,
            }
        } else {
            None
        };
        let handshake = tokio::task::spawn_blocking(move || {
            handshake_transport.handshake(
                &handshake_backend,
                &handshake_description,
                &nonce,
                &mount_identity,
            )
        })
        .await
        .map_err(|_| failed(MicroVmStage::Handshake, &spec.description.session_id))
        .and_then(|result| result)
        .and_then(|handshake| {
            handshake.verify(
                &spec.description.session_id,
                &nonce,
                spec.description.guest_manifest_sha256(),
            )?;
            if binding == ShareBinding::GuestAttestation {
                let expected = guard.challenge.as_ref().ok_or_else(|| {
                    refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch)
                })?;
                handshake.verify_mount_root(expected.expected())?;
            }
            Ok(())
        });
        if let Some(challenge) = guard.challenge.as_mut() {
            if let Err(error) = challenge.remove() {
                return guard.abort(error).await;
            }
            guard.challenge = None;
        }
        let cleared = guard
            .share
            .as_mut()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))
            .and_then(WorktreeShare::clear_mount_identity);
        if let Err(error) = handshake.and(cleared) {
            return guard.abort(error).await;
        }
        if let Err(error) = backend.record_boot_event(BootTraceKind::HandshakeAccepted) {
            return guard.abort(error).await;
        }
        let capability = match services.gateway.issue(
            &spec.description.session_id,
            &nonce,
            spec.egress_revision,
            spec.egress_account_id.as_ref(),
        ) {
            Ok(capability) => capability,
            Err(error) => return guard.abort(error).await,
        };
        guard.gateway_issued = true;
        if let Err(error) =
            services.gateway.bind_run(&spec.description.session_id, spec.description.run_id)
        {
            return guard.abort(error).await;
        }
        if let Some((setup_hosts, agent_hosts)) = spec.network_policy.as_ref()
            && let Err(error) = services.gateway.switch_policy(
                &spec.description.session_id,
                &spec.worktree.repository_id,
                setup_hosts,
                agent_hosts,
                false,
            )
        {
            return guard.abort(error).await;
        }
        if capability.is_empty()
            || capability.len()
                > FrameLimits::default().max_payload_bytes() - CONTROL_CAPABILITY.len()
        {
            return guard
                .abort(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))
                .await;
        }
        let mut payload = Vec::with_capacity(CONTROL_CAPABILITY.len() + capability.len());
        payload.extend_from_slice(CONTROL_CAPABILITY);
        payload.extend_from_slice(&capability);
        let installed = GuestFrame::new(
            GuestChannel::Control,
            spec.description.session_id.clone(),
            nonce,
            OUTPUT_SEQUENCE_START,
            payload,
            FrameLimits::default(),
        );
        let frame = match installed {
            Ok(frame) => frame,
            Err(error) => return guard.abort(error).await,
        };
        let transport = Arc::clone(&services.transport);
        let installed = tokio::task::spawn_blocking(move || transport.send(frame))
            .await
            .map_err(|_| failed(MicroVmStage::Egress, &spec.description.session_id))
            .and_then(|result| result);
        if let Err(error) = installed {
            return guard.abort(error).await;
        }
        let egress_transport = Arc::clone(&services.transport);
        let egress_backend = Arc::clone(&backend);
        let egress_id = spec.description.session_id.clone();
        let egress_started = tokio::task::spawn_blocking(move || {
            egress_transport.start_egress(&egress_backend, &egress_id, nonce, &capability)
        })
        .await
        .map_err(|_| failed(MicroVmStage::Egress, &spec.description.session_id))
        .and_then(|result| result);
        if let Err(error) = egress_started {
            return guard.abort(error).await;
        }
        if let Some(profile) = &spec.selected_cli_profile {
            let frame = match GuestFrame::new(
                GuestChannel::Control,
                spec.description.session_id.clone(),
                nonce,
                PROFILE_SEQUENCE,
                profile.install_payload(),
                FrameLimits::default(),
            ) {
                Ok(frame) => frame,
                Err(error) => return guard.abort(error).await,
            };
            guard.profile_cli = Some(profile.cli.clone());
            guard.profile_nonce = Some(nonce);
            let transport = Arc::clone(&services.transport);
            let id = spec.description.session_id.clone();
            let acknowledged = tokio::time::timeout(
                PROFILE_INSTALL_TIMEOUT,
                tokio::task::spawn_blocking(move || transport.exchange(frame)),
            )
            .await
            .map_err(|_| failed(MicroVmStage::Handshake, &id))
            .and_then(|result| result.map_err(|_| failed(MicroVmStage::Handshake, &id)))
            .and_then(|result| result)
            .and_then(|frame| {
                verify_profile_ack(
                    &frame,
                    &id,
                    &nonce,
                    CONTROL_PROFILE_INSTALLED,
                    &profile.cli,
                    PROFILE_SEQUENCE,
                )
            });
            if let Err(error) = acknowledged {
                return guard.abort(error).await;
            }
        }
        if let Err(error) = guard
            .persist(services.records.transition(
                spec.description.session_id.clone(),
                MicroVmState::Booting,
                MicroVmState::Ready,
            ))
            .await
        {
            return guard.abort(error).await;
        }
        let profile_cli = guard.profile_cli.clone();
        let (event_tx, events) = mpsc::channel(EVENT_QUEUE_CAPACITY);
        let socket_stalled_slot = event_tx
            .clone()
            .try_reserve_owned()
            .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?;
        let mut flow_limit_slots = Vec::with_capacity(FLOW_LIMIT_EVENT_RESERVATION);
        for _ in 0..FLOW_LIMIT_EVENT_RESERVATION {
            flow_limit_slots.push(
                event_tx
                    .clone()
                    .try_reserve_owned()
                    .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?,
            );
        }
        let mut egress_decision_slots = Vec::with_capacity(MAX_PENDING_EGRESS_REQUESTS);
        for _ in 0..MAX_PENDING_EGRESS_REQUESTS {
            egress_decision_slots.push(
                event_tx
                    .clone()
                    .try_reserve_owned()
                    .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?,
            );
        }
        let exit_slot = event_tx
            .clone()
            .try_reserve_owned()
            .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?;
        let (share, scratch, backend) = guard.finish()?;
        let (status_tx, _) = watch::channel(RunnerLiveness::Alive);
        let (stopped_tx, _) = watch::channel(false);
        let mut description = spec.description;
        description.state = MicroVmState::Ready;
        retain_base_view_lease(&description.session_id, spec.artifacts.base_view_lease());
        let validator = GuestFrameValidator::new(description.session_id.clone(), nonce);
        let inner = Arc::new(SessionInner {
            description,
            repository_id: spec.worktree.repository_id,
            fence: spec.fence,
            worktree_path: spec.worktree.canonical_path,
            limits: spec.limits,
            backend,
            artifacts: Mutex::new(Some(spec.artifacts)),
            share: Mutex::new(Some(Arc::new(share))),
            scratch: Mutex::new(Some(scratch)),
            services,
            runtime,
            nonce,
            egress_revision: spec.egress_revision,
            validator: Mutex::new(validator),
            event_tx,
            socket_stalled_slot: Mutex::new(Some(socket_stalled_slot)),
            flow_limit_slots: Mutex::new(flow_limit_slots),
            exit_slot: Mutex::new(Some(exit_slot)),
            sequence: AtomicU64::new(if profile_cli.is_some() {
                PROFILE_SEQUENCE
            } else {
                OUTPUT_SEQUENCE_START
            }),
            output_bytes: AtomicU64::new(0),
            stdin_closed: AtomicBool::new(false),
            stopping: Arc::new(AtomicBool::new(false)),
            terminal_event: AtomicBool::new(false),
            event_lock: Mutex::new(()),
            egress_send_lock: Mutex::new(()),
            exit: Mutex::new(None),
            first_host_failure: Mutex::new(None),
            diagnostic_failure: Mutex::new(None),
            report: Mutex::new(None),
            stop_lock: tokio::sync::Mutex::new(()),
            worktree_scan_lock: Arc::new(tokio::sync::RwLock::new(())),
            traffic_lock: Arc::new(tokio::sync::Mutex::new(())),
            status_tx,
            stopped_tx,
            profile_cli: Mutex::new(profile_cli),
            guest_mcp_servers: Mutex::new(BTreeSet::new()),
        });
        tokio::spawn(monitor(Arc::clone(&inner), egress_decision_slots));
        Ok((Self { inner, restored_environment }, events))
    }

    pub fn description(&self) -> &SessionDescription {
        &self.inner.description
    }

    pub fn vm_start_timing(&self) -> Option<VmStartTiming> {
        self.inner.backend.start_timing()
    }

    pub fn switch_network_policy(
        &self,
        setup_hosts: &[String],
        agent_hosts: &[String],
    ) -> Result<()> {
        self.inner.services.gateway.switch_policy(
            &self.inner.description.session_id,
            &self.inner.repository_id,
            setup_hosts,
            agent_hosts,
            true,
        )
    }

    async fn install_profile(&self, profile: SelectedCliProfile) -> Result<()> {
        let _traffic = Arc::clone(&self.inner.traffic_lock).lock_owned().await;
        let id = &self.inner.description.session_id;
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.profile_cli, id)?.is_some()
        {
            return Err(failed(MicroVmStage::Handshake, id));
        }
        let sequence = self.inner.next_sequence()?;
        let frame = GuestFrame::new(
            GuestChannel::Control,
            id.clone(),
            self.inner.nonce,
            sequence,
            profile.install_payload(),
            FrameLimits::default(),
        )?;
        let transport = Arc::clone(&self.inner.services.transport);
        let expected_id = id.clone();
        let reply = tokio::time::timeout(
            PROFILE_INSTALL_TIMEOUT,
            tokio::task::spawn_blocking(move || transport.exchange(frame)),
        )
        .await
        .map_err(|_| failed(MicroVmStage::Handshake, &expected_id))?
        .map_err(|_| failed(MicroVmStage::Handshake, &expected_id))??;
        verify_profile_ack(
            &reply,
            id,
            &self.inner.nonce,
            CONTROL_PROFILE_INSTALLED,
            &profile.cli,
            sequence,
        )?;
        *lock(&self.inner.profile_cli, id)? = Some(profile.cli.clone());
        Ok(())
    }

    async fn publish_environment(
        &self,
        cache: Arc<AgentEnvironmentCache>,
        key: String,
    ) -> Result<()> {
        let id = &self.inner.description.session_id;
        let scratch = lock(&self.inner.scratch, id)?
            .as_ref()
            .ok_or_else(|| failed(MicroVmStage::Stream, id))?
            .clone();
        tokio::task::spawn_blocking(move || scratch.publish_environment(&cache, &key))
            .await
            .map_err(|_| failed(MicroVmStage::Stream, id))?
    }

    pub async fn run_guest_task(&self, task: &GuestTask) -> Result<GuestTaskResult> {
        let request = task_protocol::encode_request(task)?;
        self.run_guest_task_request(
            request,
            task.limits().max_runtime,
            None,
            GuestStdinMode::Interactive,
        )
        .await
    }

    #[cfg(feature = "test-support")]
    pub async fn run_guest_cli_for_test(
        &self,
        command: &GuestCommandSpec,
    ) -> Result<GuestTaskResult> {
        let (request, descriptor) = self.prepare_cli_request(command.clone(), false).await?;
        self.run_guest_task_request(
            request,
            self.inner.limits.runtime,
            descriptor,
            command.stdin_mode,
        )
        .await
    }

    async fn run_guest_task_request(
        &self,
        request: Vec<u8>,
        runtime: Duration,
        bundle_descriptor: Option<crate::conflict_delivery::ConflictBundleFile>,
        stdin_mode: GuestStdinMode,
    ) -> Result<GuestTaskResult> {
        let traffic = Arc::clone(&self.inner.traffic_lock).lock_owned().await;
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        lock(&self.inner.share, &self.inner.description.session_id)?
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
            .revalidate()?;
        let backend = Arc::clone(&self.inner.backend);
        let flight_inner = Arc::clone(&self.inner);
        let id = self.inner.description.session_id.clone();
        let deadline = runtime.saturating_add(task_protocol::FRAME_DRAIN);
        let flight_id = id.clone();
        let flight = tokio::spawn(async move {
            let connect_id = id.clone();
            let mut stream =
                tokio::task::spawn_blocking(move || connect_worker_stream(&backend, &connect_id))
                    .await
                    .map_err(|_| failed(MicroVmStage::Stream, &id))??;
            let mut cancel_stream =
                stream.try_clone_stream().map_err(|_| failed(MicroVmStage::Stream, &id))?;
            let task_id = id.clone();
            let worker_inner = Arc::clone(&flight_inner);
            let mut worker = tokio::task::spawn_blocking(move || {
                stream.write_all(&request).map_err(|_| failed(MicroVmStage::Stream, &id))?;
                let mut protocol =
                    GuestTaskProtocol::new().with_bundle_descriptor(bundle_descriptor);
                let end = Instant::now() + deadline;
                protocol.acknowledge_until(&mut stream, end)?;
                if stdin_mode == GuestStdinMode::ClosedAfterPayload {
                    worker_inner.services.transport.close_stdin(worker_inner.next_sequence()?)?;
                    worker_inner.stdin_closed.store(true, Ordering::Release);
                }
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                loop {
                    let frame = task_protocol::read_event_frame(&mut stream, end)?;
                    if task_protocol::is_timeout_frame(&frame) {
                        task_protocol::await_close(&mut stream, end)?;
                        return Ok(GuestTaskCompletion::TimedOut);
                    }
                    let (event, residue) = protocol.decode_event(&frame)?;
                    match event {
                        SessionEvent::Stdout { bytes, .. } => {
                            stdout.extend_from_slice(bytes.as_slice())
                        }
                        SessionEvent::Stderr { bytes, .. } => {
                            stderr.extend_from_slice(bytes.as_slice())
                        }
                        SessionEvent::Exited { outcome: GuestExit::Code { code }, .. }
                            if !residue =>
                        {
                            task_protocol::await_close(&mut stream, end)?;
                            return Ok(GuestTaskCompletion::Exited(GuestTaskResult {
                                stdout,
                                stderr,
                                exit_code: code,
                            }));
                        }
                        SessionEvent::Exited { outcome: GuestExit::Signal { signal }, .. }
                            if !residue =>
                        {
                            let exit_code =
                                SIGNAL_EXIT_BASE.checked_add(signal).ok_or_else(|| {
                                    refused(
                                        MicroVmStage::Stream,
                                        MicroVmRefusal::InvalidGuestProtocol,
                                    )
                                })?;
                            task_protocol::await_close(&mut stream, end)?;
                            return Ok(GuestTaskCompletion::Exited(GuestTaskResult {
                                stdout,
                                stderr,
                                exit_code,
                            }));
                        }
                        SessionEvent::Exited { .. }
                        | SessionEvent::OutputTruncated { .. }
                        | SessionEvent::OutputFrameLimitExceeded { .. } => {
                            return Err(refused(
                                MicroVmStage::Stream,
                                MicroVmRefusal::InvalidGuestProtocol,
                            ));
                        }
                        _ => {}
                    }
                }
            });
            let result = match tokio::time::timeout(deadline, &mut worker).await {
                Ok(completed) => completed.map_err(|_| failed(MicroVmStage::Stream, &task_id))?,
                Err(_) => {
                    let mut cancellation = tokio::task::spawn_blocking(move || {
                        task_protocol::write_cancel(&mut cancel_stream)
                    });
                    let sent =
                        tokio::time::timeout(task_protocol::FRAME_DRAIN, &mut cancellation).await;
                    let cancelled = match sent {
                        Ok(Ok(result)) => result,
                        Ok(Err(_)) => Err(failed(MicroVmStage::Stream, &task_id)),
                        Err(_) => {
                            flight_inner.stopping.store(true, Ordering::Release);
                            let backend = Arc::clone(&flight_inner.backend);
                            tokio::spawn(async move {
                                let _traffic = traffic;
                                let _ = tokio::task::spawn_blocking(move || {
                                    backend.stop(DEFAULT_STOP_GRACE)
                                })
                                .await;
                                let _ = cancellation.await;
                                let _ = worker.await;
                            });
                            return Err(refused(
                                MicroVmStage::Stream,
                                MicroVmRefusal::GuestTaskTimedOut,
                            ));
                        }
                    };
                    let acknowledged =
                        tokio::time::timeout(task_protocol::FRAME_DRAIN, &mut worker).await;
                    if !matches!(
                        acknowledged,
                        Ok(Ok(Ok(GuestTaskCompletion::Exited(_) | GuestTaskCompletion::TimedOut)))
                    ) {
                        flight_inner.stopping.store(true, Ordering::Release);
                        let backend = Arc::clone(&flight_inner.backend);
                        tokio::spawn(async move {
                            let _traffic = traffic;
                            let _ = tokio::task::spawn_blocking(move || {
                                backend.stop(DEFAULT_STOP_GRACE)
                            })
                            .await;
                            let _ = worker.await;
                        });
                        let timeout =
                            refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut);
                        return Err(match cancelled {
                            Ok(()) => timeout,
                            Err(send_error) => timeout.with_cleanup(send_error),
                        });
                    }
                    let timeout = refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut);
                    return Err(match cancelled {
                        Ok(()) => timeout,
                        Err(send_error) => timeout.with_cleanup(send_error),
                    });
                }
            };
            match result {
                Ok(GuestTaskCompletion::Exited(result)) => Ok(result),
                Ok(GuestTaskCompletion::TimedOut) => {
                    Err(refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut))
                }
                Err(error) => {
                    flight_inner.stopping.store(true, Ordering::Release);
                    let backend = Arc::clone(&flight_inner.backend);
                    let cleanup =
                        tokio::task::spawn_blocking(move || backend.stop(DEFAULT_STOP_GRACE))
                            .await
                            .map_err(|_| failed(MicroVmStage::Stop, &task_id))
                            .and_then(|result| result.map(|_| ()));
                    match cleanup {
                        Ok(()) => Err(error),
                        Err(cleanup) => Err(error.with_cleanup(cleanup)),
                    }
                }
            }
        });
        flight.await.map_err(|_| failed(MicroVmStage::Stream, &flight_id))?
    }

    pub fn scratch_used_bytes(&self) -> Result<u64> {
        let id = &self.inner.description.session_id;
        let scratch = lock(&self.inner.scratch, id)?;
        scratch.as_ref().ok_or_else(|| failed(MicroVmStage::Stop, id))?.used_bytes()
    }

    pub fn record_egress_denial(&self, host: EgressHost, reason: EgressDenyReason) -> Result<()> {
        let _guard = lock(&self.inner.event_lock, &self.inner.description.session_id)?;
        if self.inner.stopping.load(Ordering::Acquire) {
            return Err(failed(MicroVmStage::Egress, &self.inner.description.session_id));
        }
        if self.inner.absorb_egress_after_exit(true)? {
            return Ok(());
        }
        if self.inner.event_tx.capacity() <= OUTPUT_EVENT_RESERVATION {
            return Err(failed(MicroVmStage::Egress, &self.inner.description.session_id));
        }
        let sequence = self.inner.next_sequence()?;
        self.inner
            .event_tx
            .try_send(SessionEvent::EgressDenied { sequence, host, reason })
            .map_err(|_| failed(MicroVmStage::Egress, &self.inner.description.session_id))
    }

    pub fn into_run_handle(self, events: SessionEvents, attempt: RunAttempt) -> Result<RunHandle> {
        Arc::new(self).into_run_handle_with_guest(events, attempt, None)
    }

    fn into_run_handle_with_guest(
        self: Arc<Self>,
        events: SessionEvents,
        attempt: RunAttempt,
        guest_mcp: Option<GuestMcpRun>,
    ) -> Result<RunHandle> {
        let run_id = self.inner.description.run_id;
        let status = self.inner.status_tx.subscribe();
        RunHandle::micro_vm(
            run_id,
            attempt,
            Box::new(RunnerVmHandle {
                session: self,
                guest_mcp,
                status,
                events: Mutex::new(Some(events)),
            }),
        )
    }

    pub async fn write_stdin(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > FrameLimits::default().max_payload_bytes() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let _traffic = self.inner.traffic_lock.lock().await;
        if self.inner.stdin_closed.load(Ordering::Acquire)
            || self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        let frame = GuestFrame::new(
            GuestChannel::Stdio(StdioChannel::Stdin),
            self.inner.description.session_id.clone(),
            self.inner.nonce,
            self.inner.next_sequence()?,
            bytes.to_vec(),
            FrameLimits::default(),
        )?;
        let transport = Arc::clone(&self.inner.services.transport);
        let id = self.inner.description.session_id.clone();
        tokio::task::spawn_blocking(move || transport.send(frame))
            .await
            .map_err(|_| failed(MicroVmStage::Stream, &id))?
    }

    pub async fn close_stdin(&self) -> Result<()> {
        let _traffic = self.inner.traffic_lock.lock().await;
        if !self.inner.stdin_closed.load(Ordering::Acquire) {
            let sequence = self.inner.next_sequence()?;
            let transport = Arc::clone(&self.inner.services.transport);
            let id = self.inner.description.session_id.clone();
            tokio::task::spawn_blocking(move || transport.close_stdin(sequence))
                .await
                .map_err(|_| failed(MicroVmStage::Stream, &id))??;
            self.inner.stdin_closed.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub async fn open_host_mcp_channel(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        port: u32,
    ) -> Result<McpHostChannel> {
        if run_id != self.inner.description.run_id
            || fence != self.inner.fence
            || port != RELAY_PORT
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::StaleFence));
        }
        let _traffic = self.inner.traffic_lock.lock().await;
        if lock(&self.inner.report, &self.inner.description.session_id)?.is_some() {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        if self.inner.stopping.load(Ordering::Acquire) {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        let inner = Arc::clone(&self.inner);
        let id = inner.description.session_id.clone();
        let hello = serde_json::to_vec(&serde_json::json!({
            "runId": run_id,
            "fence": fence.get(),
            "vmId": id.as_str(),
            "nonce": inner.nonce,
        }))
        .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?;
        let stream = tokio::task::spawn_blocking(move || {
            lock(&inner.share, &id)?
                .as_ref()
                .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
                .revalidate()?;
            inner.services.transport.open_mcp(&inner.backend, &hello)
        })
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))??;
        let writer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        let closer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        Ok(McpHostChannel {
            peer_session_id: self.inner.description.session_id.clone(),
            peer_run_id: run_id,
            peer_nonce: self.inner.nonce,
            reader: Arc::new(Mutex::new(McpReader { stream, pending: VecDeque::new() })),
            read_gate: tokio::sync::Mutex::new(()),
            writer: Arc::new(Mutex::new(writer)),
            closer: Mutex::new(closer),
            stopping: Arc::clone(&self.inner.stopping),
            relay_traffic: watch::channel(None).0,
        })
    }

    pub async fn send_inbox_doorbell(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> Result<()> {
        if run_id != self.inner.description.run_id || fence != self.inner.fence {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::StaleFence));
        }
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        lock(&self.inner.share, &self.inner.description.session_id)?
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
            .revalidate()?;
        let request = task_protocol::encode_inbox_doorbell(revision)?;
        let backend = Arc::clone(&self.inner.backend);
        let id = self.inner.description.session_id.clone();
        tokio::task::spawn_blocking(move || {
            let mut stream = backend.connect_vsock(RELAY_PORT)?;
            let deadline = Instant::now() + task_protocol::DOORBELL_DEADLINE;
            stream.write_all(&request).map_err(|_| failed(MicroVmStage::Stream, &id))?;
            let mut protocol = GuestTaskProtocol::new();
            protocol.acknowledge_until(&mut stream, deadline)?;
            let (event, residue) = protocol.next(&mut stream, deadline)?;
            if residue {
                return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
            }
            match event {
                SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. } => Ok(()),
                SessionEvent::Exited { outcome: GuestExit::Code { code }, .. } => Err(refused(
                    MicroVmStage::Stream,
                    MicroVmRefusal::InboxDoorbellDeliveryFailed { exit_code: code },
                )),
                _ => Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
            }
        })
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?
    }

    async fn launch_cli(&self, command: GuestCommandSpec, environment_overlay: bool) -> Result<()> {
        let stdin_mode = command.stdin_mode;
        let (request, bundle_descriptor) =
            self.prepare_cli_request(command, environment_overlay).await?;
        self.launch_guest_request(request, stdin_mode, bundle_descriptor).await
    }

    async fn prepare_cli_request(
        &self,
        command: GuestCommandSpec,
        environment_overlay: bool,
    ) -> Result<(Vec<u8>, Option<crate::conflict_delivery::ConflictBundleFile>)> {
        let runtime = self.inner.limits.runtime;
        let bundle_descriptor =
            crate::conflict_delivery::launch_descriptor(&command.input, &command.stdin)?;
        let request = if bundle_descriptor.is_some() {
            let inner = Arc::clone(&self.inner);
            tokio::task::spawn_blocking(move || {
                let _scan_guard = inner.worktree_scan_lock.blocking_write();
                let mut share = lock(&inner.share, &inner.description.session_id)?;
                let share = share.as_mut().ok_or_else(|| Error::MicroVmHostRejected {
                    cause: Box::new(HostFailureCause::new(
                        HostOperation::Scan,
                        MicroVmStage::ShareRevalidation,
                        HostPredicate::SharePresent,
                    )),
                })?;
                let share = Arc::get_mut(share)
                    .ok_or_else(|| failed(MicroVmStage::Mount, &inner.description.session_id))?;
                crate::conflict_delivery::stage_for_launch(share, &command.input, &command.stdin)?;
                let request = task_protocol::encode_cli_request(
                    &command,
                    runtime,
                    crate::MAX_WORKER_OUTPUT_UPDATES,
                    environment_overlay,
                )?;
                crate::conflict_delivery::verify_staged_for_launch(
                    share,
                    &command.input,
                    &command.stdin,
                )?;
                Ok::<_, Error>(request)
            })
            .await
            .map_err(|_| failed(MicroVmStage::Mount, &self.inner.description.session_id))??
        } else {
            task_protocol::encode_cli_request(
                &command,
                runtime,
                crate::MAX_WORKER_OUTPUT_UPDATES,
                environment_overlay,
            )?
        };
        Ok((request, bundle_descriptor))
    }

    async fn launch_guest_request(
        &self,
        request: Vec<u8>,
        stdin_mode: GuestStdinMode,
        bundle_descriptor: Option<crate::conflict_delivery::ConflictBundleFile>,
    ) -> Result<()> {
        let runtime = self.inner.limits.runtime;
        let acknowledgment_timeout = cli_ack_timeout(bundle_descriptor.as_ref(), runtime)?;
        let backend = Arc::clone(&self.inner.backend);
        let id = self.inner.description.session_id.clone();
        let (mut stream, mut protocol) = tokio::time::timeout(
            acknowledgment_timeout,
            tokio::task::spawn_blocking(move || {
                let mut stream = backend.connect_vsock(RELAY_PORT)?;
                stream.write_all(&request).map_err(|_| failed(MicroVmStage::Stream, &id))?;
                let mut protocol =
                    GuestTaskProtocol::with_output_updates(crate::MAX_WORKER_OUTPUT_UPDATES)?
                        .with_bundle_descriptor(bundle_descriptor);
                protocol.acknowledge_until(&mut stream, Instant::now() + acknowledgment_timeout)?;
                Ok::<_, Error>((stream, protocol))
            }),
        )
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))??;
        if stdin_mode == GuestStdinMode::ClosedAfterPayload {
            self.close_stdin().await?;
        }
        let inner = Arc::clone(&self.inner);
        let _reader = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + runtime + task_protocol::FRAME_DRAIN;
            let result = loop {
                if inner.stopping.load(Ordering::Acquire) {
                    break Err(failed(MicroVmStage::Stream, &inner.description.session_id));
                }
                match protocol.next(&mut stream, deadline) {
                    Ok((SessionEvent::Exited { outcome, .. }, residue)) => {
                        let mut exit = match lock(&inner.exit, &inner.description.session_id) {
                            Ok(exit) => exit,
                            Err(error) => break Err(error),
                        };
                        let recorded = match exit.as_ref() {
                            Some(
                                recorded @ (GuestExit::HostRejected { .. }
                                | GuestExit::SubscriptionRefreshFailed
                                | GuestExit::Refused { .. }),
                            ) => recorded.clone(),
                            _ if residue => GuestExit::Failed { stage: MicroVmStage::Stream },
                            _ => outcome,
                        };
                        *exit = Some(recorded.clone());
                        drop(exit);
                        if let Err(error) = inner.emit_exit_event(&recorded) {
                            break Err(error);
                        }
                        break Ok(!residue);
                    }
                    Ok((event, _)) => {
                        if let Err(error) = forward_cli_event(&inner, event) {
                            break Err(error);
                        }
                    }
                    Err(error) => break Err(error),
                }
            };
            let failed_cli = !matches!(result, Ok(true));
            let recorded = match &result {
                Err(error) => record_host_failure(&inner, error, MicroVmStage::Stream),
                Ok(_) => Ok(()),
            };
            let runtime_handle = inner.runtime.clone();
            let _stop = runtime_handle.spawn(async move {
                let _ = stop_inner_with_failure(
                    &inner,
                    DEFAULT_STOP_GRACE,
                    failed_cli || recorded.is_err(),
                )
                .await;
            });
        });
        Ok(())
    }

    pub(crate) fn install_guest_mcp_server(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        launch: &GuestMcpLaunch,
    ) -> Result<()> {
        let (payload, reply) = launch.install_command()?;
        self.exchange_guest_mcp_command_unchecked(run_id, fence, repository_root, &payload, &reply)
    }

    pub fn exchange_guest_mcp_command(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        payload: &[u8],
        expected_reply: &[u8],
    ) -> Result<()> {
        if payload.starts_with(GUEST_MCP_INSTALL_COMMAND) {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected });
        }
        self.exchange_guest_mcp_command_unchecked(
            run_id,
            fence,
            repository_root,
            payload,
            expected_reply,
        )
    }

    fn exchange_guest_mcp_command_unchecked(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        payload: &[u8],
        expected_reply: &[u8],
    ) -> Result<()> {
        if run_id != self.inner.description.run_id
            || fence != self.inner.fence
            || repository_root != self.inner.worktree_path.as_path()
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::StaleFence));
        }
        let _traffic = self
            .inner
            .traffic_lock
            .try_lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        lock(&self.inner.share, &self.inner.description.session_id)?
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
            .revalidate()?;
        let frame = GuestFrame::new(
            GuestChannel::Control,
            self.inner.description.session_id.clone(),
            self.inner.nonce,
            self.inner.next_sequence()?,
            payload.to_vec(),
            FrameLimits::default(),
        )?;
        let expected_sequence = frame
            .sequence()
            .checked_add(OUTPUT_SEQUENCE_STEP)
            .ok_or_else(|| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        let reply = bounded_guest_mcp_exchange(&self.inner, frame)?;
        if reply.channel() != GuestChannel::Control
            || reply.session_id() != &self.inner.description.session_id
            || reply.nonce() != &self.inner.nonce
            || reply.sequence() != expected_sequence
            || reply.payload() != expected_reply
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(())
    }

    pub fn mark_guest_mcp_server(&self, server_id: &str) -> Result<()> {
        lock(&self.inner.guest_mcp_servers, &self.inner.description.session_id)?
            .insert(server_id.to_owned());
        Ok(())
    }

    pub(crate) fn unmark_guest_mcp_server(&self, server_id: &str) -> Result<()> {
        lock(&self.inner.guest_mcp_servers, &self.inner.description.session_id)?.remove(server_id);
        Ok(())
    }

    pub async fn stop(&self, grace: Duration) -> Result<TeardownReport> {
        stop_inner(&self.inner, grace).await
    }
}

impl Drop for MicroVmSession {
    fn drop(&mut self) {
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            let _ = stop_inner(&inner, DEFAULT_STOP_GRACE).await;
        });
    }
}

impl SessionInner {
    fn next_sequence(&self) -> Result<u64> {
        self.sequence
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                value.checked_add(OUTPUT_SEQUENCE_STEP)
            })
            .map(|value| value + OUTPUT_SEQUENCE_STEP)
            .map_err(|_| failed(MicroVmStage::Stream, &self.description.session_id))
    }

    fn absorb_egress_after_exit(&self, denied: bool) -> Result<bool> {
        if !self.terminal_event.load(Ordering::Acquire) {
            return Ok(false);
        }
        if denied {
            record_host_failure(
                self,
                &refused(MicroVmStage::Egress, MicroVmRefusal::EgressDenied),
                MicroVmStage::Egress,
            )?;
        }
        Ok(true)
    }

    async fn emit_egress(
        &self,
        decision: GatewayEgressDecision,
        flow: &EgressFlow,
    ) -> Result<bool> {
        let denied = matches!(decision.verdict, GatewayEgressVerdict::Denied(_));
        let reserved = tokio::time::timeout(EGRESS_EVENT_TIMEOUT, self.event_tx.reserve()).await;
        let _guard = lock(&self.event_lock, &self.description.session_id)?;
        if self.stopping.load(Ordering::Acquire) {
            return Err(failed(MicroVmStage::Egress, &self.description.session_id));
        }
        if self.absorb_egress_after_exit(denied)? {
            return Ok(true);
        }
        let permit = match reserved {
            Ok(result) => {
                result.map_err(|_| failed(MicroVmStage::Egress, &self.description.session_id))?
            }
            Err(_) => {
                let slot = lock(&flow.decision_slot, &self.description.session_id)?
                    .take()
                    .ok_or_else(|| failed(MicroVmStage::Egress, &self.description.session_id))?;
                let sequence = self.next_sequence()?;
                let reason = match decision.verdict {
                    GatewayEgressVerdict::Denied(reason) => reason,
                    GatewayEgressVerdict::Allowed { .. } => EgressDenyReason::TransportFailed,
                };
                slot.send(SessionEvent::EgressDenied { sequence, host: decision.host, reason });
                return Ok(false);
            }
        };
        let sequence = self.next_sequence()?;
        let event = match decision.verdict {
            GatewayEgressVerdict::Allowed { status, elapsed_ms } => {
                SessionEvent::EgressAllowed { sequence, host: decision.host, status, elapsed_ms }
            }
            GatewayEgressVerdict::Denied(reason) => {
                SessionEvent::EgressDenied { sequence, host: decision.host, reason }
            }
        };
        permit.send(event);
        Ok(true)
    }

    fn emit_socket_stalled(&self) -> Result<()> {
        let _guard = lock(&self.event_lock, &self.description.session_id)?;
        if self.absorb_egress_after_exit(true)? {
            return Ok(());
        }
        let sequence = self.next_sequence()?;
        let host = EgressHost::try_from(INVALID_EGRESS_HOST.to_owned())?;
        let slot = lock(&self.socket_stalled_slot, &self.description.session_id)?
            .take()
            .ok_or_else(|| failed(MicroVmStage::Egress, &self.description.session_id))?;
        slot.send(SessionEvent::EgressDenied {
            sequence,
            host,
            reason: EgressDenyReason::SocketStalled,
        });
        Ok(())
    }

    fn emit_flow_limit(&self) -> Result<()> {
        let _guard = lock(&self.event_lock, &self.description.session_id)?;
        if self.absorb_egress_after_exit(true)? {
            return Ok(());
        }
        let sequence = self.next_sequence()?;
        let host = EgressHost::try_from(INVALID_EGRESS_HOST.to_owned())?;
        let event =
            SessionEvent::EgressDenied { sequence, host, reason: EgressDenyReason::FlowLimit };
        match self.event_tx.try_reserve() {
            Ok(permit) => permit.send(event),
            Err(mpsc::error::TrySendError::Full(_)) => {
                let slot =
                    lock(&self.flow_limit_slots, &self.description.session_id)?.pop().ok_or_else(
                        || refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled),
                    )?;
                slot.send(event);
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return Err(failed(MicroVmStage::Egress, &self.description.session_id));
            }
        }
        Ok(())
    }

    fn emit_exit_event(&self, outcome: &GuestExit) -> Result<()> {
        let _event_guard = lock(&self.event_lock, &self.description.session_id)?;
        if !self.terminal_event.swap(true, Ordering::AcqRel) {
            let sequence = self.next_sequence()?;
            if !self.event_tx.is_closed() {
                let slot = lock(&self.exit_slot, &self.description.session_id)?
                    .take()
                    .ok_or_else(|| failed(MicroVmStage::Stream, &self.description.session_id))?;
                slot.send(SessionEvent::Exited { sequence, outcome: outcome.clone() });
            }
        }
        Ok(())
    }

    fn emit_exit(&self, outcome: GuestExit) -> Result<()> {
        let event = self.emit_exit_event(&outcome);
        self.status_tx.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(outcome)));
        event
    }
}

fn replenish_egress_decision_slots(
    inner: &SessionInner,
    active_requests: usize,
    slots: &mut Vec<mpsc::OwnedPermit<SessionEvent>>,
) -> Result<()> {
    while slots.len() + active_requests < MAX_PENDING_EGRESS_REQUESTS {
        match inner.event_tx.clone().try_reserve_owned() {
            Ok(slot) => slots.push(slot),
            Err(mpsc::error::TrySendError::Full(_)) => break,
            Err(mpsc::error::TrySendError::Closed(_)) => {
                return Err(failed(MicroVmStage::Egress, &inner.description.session_id));
            }
        }
    }
    Ok(())
}

async fn monitor(
    inner: Arc<SessionInner>,
    mut egress_decision_slots: Vec<mpsc::OwnedPermit<SessionEvent>>,
) {
    let deadline = inner.services.clock.now() + inner.limits.runtime;
    let mut stopped = inner.stopped_tx.subscribe();
    let mut requests = tokio::task::JoinSet::new();
    let mut refusals = tokio::task::JoinSet::new();
    let mut uploads = tokio::task::JoinSet::new();
    let mut retired_upgrades = VecDeque::new();
    let mut egress_flows: BTreeMap<u64, Arc<EgressFlow>> = BTreeMap::new();
    let mut worktree_scans = tokio::task::JoinSet::new();
    let mut next_worktree_check = tokio::time::Instant::now() + WORKTREE_CHECK_INTERVAL;
    let outcome = loop {
        if *stopped.borrow() {
            return;
        }
        if let Err(error) =
            replenish_egress_decision_slots(&inner, requests.len(), &mut egress_decision_slots)
        {
            break Err(error);
        }
        tokio::select! {
            biased;
            exit = inner.backend.wait() => break exit,
            changed = stopped.changed() => {
                if changed.is_ok() && *stopped.borrow() { return; }
                break Err(failed(MicroVmStage::Stop, &inner.description.session_id));
            }
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                break Err(failed(MicroVmStage::Stream, &inner.description.session_id));
            }
            result = requests.join_next(), if !requests.is_empty() => {
                match result {
                    Some(Ok((request_id, Ok(())))) => {
                        if let Some(flow) = egress_flows.remove(&request_id) {
                            flow.cancelled.send_replace(true);
                            let upgraded = lock(&flow.duplex, &inner.description.session_id)
                                .map(|sender| sender.is_some());
                            match upgraded {
                                Ok(true) => {
                                    if retired_upgrades.len() == MAX_RETIRED_EGRESS_UPGRADES {
                                        retired_upgrades.pop_front();
                                    }
                                    retired_upgrades.push_back(request_id);
                                }
                                Ok(false) => {}
                                Err(error) => break Err(error),
                            }
                        }
                    }
                    Some(Ok((_, Err(error @ Error::MicroVmRefused { reason: MicroVmRefusal::EgressSocketStalled, .. })))) => {
                        if let Err(event_error) = inner.emit_socket_stalled() {
                            break Err(error.with_cleanup(event_error));
                        }
                        break Err(error);
                    }
                    Some(Ok((_, Err(error)))) => break Err(error),
                    Some(Err(error)) => break Err(egress_join_error(Some(error))),
                    None => break Err(egress_join_error(None)),
                }
            }
            result = uploads.join_next(), if !uploads.is_empty() => {
                match result {
                    Some(Ok(Ok(()))) => {}
                    Some(Ok(Err(error))) => break Err(error),
                    Some(Err(error)) => break Err(egress_join_error(Some(error))),
                    None => break Err(egress_join_error(None)),
                }
            }
            result = refusals.join_next(), if !refusals.is_empty() => {
                if let Err(error) = complete_egress_refusal(&inner, result) {
                    break Err(error);
                }
            }
            result = worktree_scans.join_next(), if !worktree_scans.is_empty() => {
                match result {
                    Some(Ok(Ok(()))) => {
                        next_worktree_check = tokio::time::Instant::now() + WORKTREE_CHECK_INTERVAL;
                    }
                    Some(Ok(Err(error))) => break Err(error),
                    Some(Err(error)) => break Err(worktree_scan_join_error(Some(error))),
                    None => break Err(worktree_scan_join_error(None)),
                }
            }
            _ = tokio::time::sleep_until(next_worktree_check), if worktree_scans.is_empty() && !inner.stopping.load(Ordering::Acquire) => {
                let scan_inner = Arc::clone(&inner);
                worktree_scans.spawn_blocking(move || {
                    let _scan_guard = scan_inner.worktree_scan_lock.blocking_read();
                    if scan_inner.stopping.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let share = lock(&scan_inner.share, &scan_inner.description.session_id)?
                        .as_ref()
                        .cloned()
                        .ok_or_else(|| Error::MicroVmHostRejected { cause: Box::new(HostFailureCause::new(HostOperation::Scan, MicroVmStage::ShareRevalidation, HostPredicate::SharePresent)) })?;
                    let revalidator = Arc::clone(&scan_inner.services.worktree_revalidator);
                    revalidator(&share)
                });
            }
            _ = inner.event_tx.closed() => break Ok(GuestExit::Lost),
            frame = inner.services.transport.next() => {
                let result = match frame {
                    Ok(frame) if frame.channel() == GuestChannel::Egress => {
                        let validation = lock(&inner.event_lock, &inner.description.session_id)
                            .and_then(|_guard| {
                                lock(&inner.validator, &inner.description.session_id)?
                                    .accept(&frame)
                            })
                            .and_then(|()| replenish_egress_decision_slots(
                                &inner,
                                requests.len(),
                                &mut egress_decision_slots,
                            ));
                        if validation.is_ok() && matches!(frame.payload().first(), Some(&EGRESS_CREDIT) | Some(&EGRESS_CANCEL) | Some(&EGRESS_DUPLEX_DATA)) {
                            accept_egress_control(&inner, &mut egress_flows, &retired_upgrades, &mut uploads, frame.payload())
                        } else if validation.is_ok()
                            && egress_flows.len() < MAX_PENDING_EGRESS_REQUESTS
                            && let Some(decision_slot) = egress_decision_slots.pop()
                        {
                            let request_id = frame.sequence();
                            match egress_initial_credit(frame.payload()) {
                                Ok(credits) => {
                                    let flow = Arc::new(EgressFlow::new(credits, Some(decision_slot)));
                                    egress_flows.insert(request_id, Arc::clone(&flow));
                                    let request_inner = Arc::clone(&inner);
                                    requests.spawn(async move {
                                        (request_id, accept_egress(&request_inner, frame, &flow).await)
                                    });
                                    validation
                                }
                                Err(_) => {
                                    let flow = Arc::new(EgressFlow::new(EGRESS_ERROR_REPLY_CREDITS, Some(decision_slot)));
                                    egress_flows.insert(request_id, Arc::clone(&flow));
                                    let request_inner = Arc::clone(&inner);
                                    requests.spawn(async move {
                                        (request_id, accept_egress(&request_inner, frame, &flow).await)
                                    });
                                    validation
                                }
                            }
                        } else if validation.is_ok() {
                            if let Err(error) = inner.emit_flow_limit() {
                                if let Err(event_error) = inner.emit_socket_stalled() {
                                    break Err(error.with_cleanup(event_error));
                                }
                                break Err(error);
                            }
                            if refusals.len() >= MAX_PENDING_EGRESS_REFUSALS {
                                if let Some(completed) = refusals.try_join_next() {
                                    if let Err(error) = complete_egress_refusal(&inner, Some(completed)) {
                                        break Err(error);
                                    }
                                } else {
                                    let error = refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled);
                                    if let Err(event_error) = inner.emit_socket_stalled() {
                                        break Err(error.with_cleanup(event_error));
                                    }
                                    break Err(error);
                                }
                            }
                            let refusal_inner = Arc::clone(&inner);
                            let request_id = frame.sequence();
                            let refusal_host = match EgressHost::try_from(INVALID_EGRESS_HOST.to_owned()) {
                                Ok(host) => host,
                                Err(error) => break Err(error),
                            };
                            refusals.spawn(async move {
                                send_egress_response(
                                    &refusal_inner,
                                    request_id,
                                    &refusal_host,
                                    Err(failed(MicroVmStage::Egress, &refusal_inner.description.session_id)),
                                    &EgressFlow::new(EGRESS_ERROR_REPLY_CREDITS, None),
                                ).await
                            });
                            Ok(())
                        } else {
                            validation
                        }
                    }
                    Ok(frame) => accept_output(&inner, frame),
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => {}
                    Err(error) => break Err(error),
                }
            }
        }
    };
    let recorded = match &outcome {
        Err(error) => record_host_failure(&inner, error, MicroVmStage::Stream),
        Ok(_) => lock(&inner.exit, &inner.description.session_id).map(|mut slot| {
            if slot.is_none() {
                *slot = Some(GuestExit::Failed { stage: MicroVmStage::Stream });
            }
        }),
    };
    let failure = outcome.is_err() || recorded.is_err();
    let _ = stop_inner_with_failure(&inner, DEFAULT_STOP_GRACE, failure).await;
}

pub fn failed_guest_exit(error: &Error, stage: MicroVmStage) -> GuestExit {
    match error.root_cause() {
        Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed } => {
            GuestExit::SubscriptionRefreshFailed
        }
        _ => {
            GuestExit::HostRejected { cause: Box::new(HostFailureCause::from_error(error, stage)) }
        }
    }
}

pub fn worktree_scan_join_error(error: Option<tokio::task::JoinError>) -> Error {
    host_join_error(error, HostOperation::ScanJoin, MicroVmStage::ShareRevalidation)
}

fn egress_join_error(error: Option<tokio::task::JoinError>) -> Error {
    host_join_error(error, HostOperation::EgressJoin, MicroVmStage::Egress)
}

fn host_join_error(
    error: Option<tokio::task::JoinError>,
    operation: HostOperation,
    phase: MicroVmStage,
) -> Error {
    let mut cause = HostFailureCause::new(operation, phase, HostPredicate::TaskCompleted);
    cause.source = match error {
        Some(error) if error.is_panic() => HostFailureSource::TaskPanicked,
        Some(_) => HostFailureSource::TaskCancelled,
        None => HostFailureSource::TaskMissing,
    };
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

const MAX_HOST_CLEANUP_CAUSES: usize = 4;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostFailureDiagnostic<'a> {
    session_id: &'a MicroVmSessionId,
    run_id: AgentRunId,
    timestamp_ms: u128,
    first_failure: &'a HostFailureCause,
    cleanup_failures: Vec<HostFailureCause>,
    cleanup_truncated: bool,
}

fn record_host_failure(inner: &SessionInner, error: &Error, stage: MicroVmStage) -> Result<()> {
    let id = &inner.description.session_id;
    if inner.stopping.load(Ordering::Acquire)
        && !matches!(
            error.root_cause(),
            Error::MicroVmHostRejected { .. }
                | Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestProtocolVersionSkew { .. }
                        | MicroVmRefusal::EgressDenied,
                    ..
                }
        )
    {
        return Ok(());
    }
    let mut first = lock(&inner.first_host_failure, id)?;
    if first.is_some() {
        return Ok(());
    }
    let cause = HostFailureCause::from_error(error, stage);
    *first = Some(cause.clone());
    *lock(&inner.exit, id)? = Some(failed_guest_exit(error, stage));
    let written = write_host_failure_diagnostic(inner, error, &cause);
    if let Err(write_error) = &written {
        *lock(&inner.diagnostic_failure, id)? =
            Some(HostFailureCause::from_error(write_error, MicroVmStage::Stop));
    }
    written
}

fn write_host_failure_diagnostic(
    inner: &SessionInner,
    error: &Error,
    cause: &HostFailureCause,
) -> Result<()> {
    let id = &inner.description.session_id;
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failed(MicroVmStage::Stop, id))?
        .as_millis();
    let mut cleanup_failures = Vec::new();
    let mut pending = vec![error];
    let mut primary = true;
    let mut cleanup_truncated = false;
    while let Some(current) = pending.pop() {
        if let Some(cleanup) = current.cleanup() {
            pending.push(cleanup);
        }
        if let Some(first) = current.primary() {
            pending.push(first);
            continue;
        }
        if primary {
            primary = false;
            continue;
        }
        if cleanup_failures.len() == MAX_HOST_CLEANUP_CAUSES {
            cleanup_truncated = true;
            break;
        }
        cleanup_failures.push(HostFailureCause::from_error(current, MicroVmStage::Stop));
    }
    let mut diagnostic = HostFailureDiagnostic {
        session_id: id,
        run_id: inner.description.run_id,
        timestamp_ms,
        first_failure: cause,
        cleanup_truncated,
        cleanup_failures,
    };
    let bytes = loop {
        let bytes = serde_json::to_vec(&diagnostic).map_err(|_| failed(MicroVmStage::Stop, id))?;
        if bytes.len() <= super::overlay::MAX_HOST_FAILURE_DIAGNOSTIC_BYTES {
            break bytes;
        }
        diagnostic.cleanup_failures.pop().ok_or_else(|| failed(MicroVmStage::Stop, id))?;
        diagnostic.cleanup_truncated = true;
    };
    let scratch = lock(&inner.scratch, id)?;
    scratch
        .as_ref()
        .ok_or_else(|| failed(MicroVmStage::Stop, id))?
        .write_host_failure_diagnostic(&bytes)
}

fn complete_egress_refusal(
    inner: &SessionInner,
    result: Option<std::result::Result<Result<()>, tokio::task::JoinError>>,
) -> Result<()> {
    match result {
        Some(Ok(Ok(()))) => Ok(()),
        Some(Ok(Err(
            error @ Error::MicroVmRefused { reason: MicroVmRefusal::EgressSocketStalled, .. },
        ))) => match inner.emit_socket_stalled() {
            Ok(()) => Err(error),
            Err(event_error) => Err(error.with_cleanup(event_error)),
        },
        Some(Ok(Err(error))) => Err(error),
        Some(Err(error)) => Err(egress_join_error(Some(error))),
        None => Err(egress_join_error(None)),
    }
}

struct EgressFlow {
    credits: Semaphore,
    cancelled: watch::Sender<bool>,
    decision_slot: Mutex<Option<mpsc::OwnedPermit<SessionEvent>>>,
    duplex: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    duplex_bytes: AtomicUsize,
    upload_pending: AtomicBool,
}

impl EgressFlow {
    fn new(credits: usize, decision_slot: Option<mpsc::OwnedPermit<SessionEvent>>) -> Self {
        let (cancelled, _) = watch::channel(false);
        Self {
            credits: Semaphore::new(credits),
            cancelled,
            decision_slot: Mutex::new(decision_slot),
            duplex: Mutex::new(None),
            duplex_bytes: AtomicUsize::new(0),
            upload_pending: AtomicBool::new(false),
        }
    }

    async fn cancelled(&self) {
        let mut receiver = self.cancelled.subscribe();
        while !*receiver.borrow() {
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }

    async fn reserve(
        &self,
        id: &MicroVmSessionId,
    ) -> Result<Option<tokio::sync::SemaphorePermit<'_>>> {
        tokio::select! {
            biased;
            () = self.cancelled() => Ok(None),
            permit = self.credits.acquire() => permit.map(Some)
                .map_err(|_| failed(MicroVmStage::Egress, id)),
        }
    }
}

fn egress_initial_credit(payload: &[u8]) -> Result<usize> {
    let invalid = || refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol);
    if payload.first() != Some(&EGRESS_REQUEST) {
        return Err(invalid());
    }
    let bytes: [u8; EGRESS_CREDIT_BYTES] = payload
        .get(EGRESS_OPCODE_BYTES..EGRESS_OPCODE_BYTES + EGRESS_CREDIT_BYTES)
        .ok_or_else(invalid)?
        .try_into()
        .map_err(|_| invalid())?;
    let credits = usize::try_from(u32::from_be_bytes(bytes)).map_err(|_| invalid())?;
    if credits == 0 || credits > MAX_QUEUED_EGRESS_REPLY_FRAMES {
        return Err(invalid());
    }
    Ok(credits)
}

fn accept_egress_control(
    inner: &Arc<SessionInner>,
    flows: &mut BTreeMap<u64, Arc<EgressFlow>>,
    retired_upgrades: &VecDeque<u64>,
    uploads: &mut tokio::task::JoinSet<Result<()>>,
    payload: &[u8],
) -> Result<()> {
    let request_id = payload
        .get(EGRESS_OPCODE_BYTES..EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or_else(|| refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))?;
    match payload.first() {
        Some(&EGRESS_DUPLEX_DATA) => {
            let invalid = || refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol);
            let data = &payload[EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES..];
            if data.is_empty() || data.len() > MAX_EGRESS_DUPLEX_CHUNK_BYTES {
                return Err(invalid());
            }
            if retired_upgrades.contains(&request_id) {
                return Ok(());
            }
            let flow = flows.get(&request_id).ok_or_else(invalid)?;
            let sender =
                flow.duplex.lock().map_err(|_| invalid())?.as_ref().ok_or_else(invalid)?.clone();
            flow.duplex_bytes
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| {
                    total.checked_add(data.len()).filter(|total| *total <= MAX_EGRESS_STREAM_BYTES)
                })
                .map_err(|_| invalid())?;
            if uploads.len() >= MAX_PENDING_EGRESS_UPLOADS
                || flow.upload_pending.swap(true, Ordering::AcqRel)
            {
                return Err(invalid());
            }
            let inner = Arc::clone(inner);
            let flow = Arc::clone(flow);
            let data = data.to_vec();
            uploads.spawn(async move {
                tokio::select! {
                    biased;
                    () = flow.cancelled() => return Ok(()),
                    () = sender.closed() => return Ok(()),
                    permit = sender.reserve() => {
                        match permit {
                            Ok(permit) => { permit.send(data); }
                            Err(_) => {
                                send_egress_stream_frame(&inner, request_id,
                                    vec![EGRESS_STREAM_FAILED], &flow).await?;
                                flow.cancelled.send_replace(true);
                                return Ok(());
                            }
                        }
                    }
                }
                flow.upload_pending.store(false, Ordering::Release);
                send_egress_stream_frame(&inner, request_id, vec![EGRESS_UPLOAD_CREDIT], &flow)
                    .await?;
                Ok(())
            });
            Ok(())
        }
        Some(&EGRESS_CANCEL) if payload.len() == EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES => {
            if let Some(flow) = flows.remove(&request_id) {
                flow.cancelled.send_replace(true);
            }
            Ok(())
        }
        Some(&EGRESS_CREDIT)
            if payload.len()
                == EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES + EGRESS_CREDIT_BYTES =>
        {
            let bytes: [u8; EGRESS_CREDIT_BYTES] = payload
                [EGRESS_OPCODE_BYTES + EGRESS_REQUEST_ID_BYTES..]
                .try_into()
                .map_err(|_| refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))?;
            let credits = usize::try_from(u32::from_be_bytes(bytes))
                .map_err(|_| refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))?;
            if credits == 0 || credits > MAX_QUEUED_EGRESS_REPLY_FRAMES {
                return Err(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol));
            }
            if let Some(flow) = flows.get(&request_id) {
                if flow.credits.available_permits() + credits > MAX_QUEUED_EGRESS_REPLY_FRAMES {
                    return Err(refused(
                        MicroVmStage::Egress,
                        MicroVmRefusal::InvalidGuestProtocol,
                    ));
                }
                flow.credits.add_permits(credits);
            }
            Ok(())
        }
        _ => Err(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol)),
    }
}

async fn accept_egress(
    inner: &Arc<SessionInner>,
    frame: GuestFrame,
    flow: &EgressFlow,
) -> Result<()> {
    let request_id = frame.sequence();
    let (mut outcome, response_host) = match frame
        .payload()
        .get(EGRESS_OPCODE_BYTES + EGRESS_CREDIT_BYTES..)
        .filter(|_| egress_initial_credit(frame.payload()).is_ok())
        .and_then(|payload| serde_json::from_slice::<GatewayEgressRequest>(payload).ok())
    {
        Some(request) => {
            let host = egress_event_host(&request.url)?;
            let response_host = host.clone();
            let outcome = tokio::select! {
            biased;
            () = flow.cancelled() => return Ok(()),
            result = inner.services.gateway.request(
                inner.description.session_id.clone(),
                inner.nonce,
                inner.egress_revision,
                request,
            ) => match result {
                Ok(outcome) => outcome,
                Err(error) => GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host,
                        verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
                    }],
                    response: Err(error),
                },
            },
            };
            (outcome, response_host)
        }
        None => {
            let host = EgressHost::try_from(INVALID_EGRESS_HOST.to_owned())?;
            (
                GatewayEgressOutcome {
                    decisions: vec![GatewayEgressDecision {
                        host: host.clone(),
                        verdict: GatewayEgressVerdict::Denied(EgressDenyReason::InvalidRequest),
                    }],
                    response: Err(refused(
                        MicroVmStage::Egress,
                        MicroVmRefusal::InvalidGuestProtocol,
                    )),
                },
                host,
            )
        }
    };
    if outcome.response.is_err()
        && !outcome
            .decisions
            .iter()
            .any(|decision| matches!(&decision.verdict, GatewayEgressVerdict::Denied(_)))
    {
        outcome.decisions.push(GatewayEgressDecision {
            host: response_host.clone(),
            verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
        });
    }
    let refresh_failed = matches!(
        &outcome.response,
        Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
    );
    for decision in outcome.decisions {
        let delivery = inner.emit_egress(decision, flow).await;
        if !matches!(delivery, Ok(true)) {
            let error = match delivery {
                Ok(_) => failed(MicroVmStage::Egress, &inner.description.session_id),
                Err(error) => error,
            };
            send_egress_response(inner, request_id, &response_host, Err(error), flow).await?;
            if refresh_failed {
                return Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed });
            }
            return Ok(());
        }
    }
    send_egress_response(inner, request_id, &response_host, outcome.response, flow).await?;
    if refresh_failed {
        return Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed });
    }
    Ok(())
}

fn egress_event_host(raw: &str) -> Result<EgressHost> {
    let host = match url::Url::parse(raw) {
        Ok(url) => match url.host_str() {
            Some(host) if EgressHost::try_from(host.to_owned()).is_ok() => host.to_owned(),
            _ => INVALID_EGRESS_HOST.to_owned(),
        },
        Err(_) => INVALID_EGRESS_HOST.to_owned(),
    };
    EgressHost::try_from(host)
}

async fn send_egress_response(
    inner: &Arc<SessionInner>,
    request_id: u64,
    response_host: &EgressHost,
    response: Result<GatewayEgressResponse>,
    flow: &EgressFlow,
) -> Result<()> {
    let (status, body) = match response {
        Ok(response) => (response.status, response.body),
        Err(Error::MicroVmFailed { stage: MicroVmStage::Egress, .. }) => {
            (EGRESS_UNAVAILABLE_STATUS, GatewayEgressBody::Complete(Vec::new()))
        }
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDnsTimedOut,
        }) => (EGRESS_UNAVAILABLE_STATUS, GatewayEgressBody::Complete(Vec::new())),
        Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed }) => {
            (EGRESS_UNAVAILABLE_STATUS, GatewayEgressBody::Complete(Vec::new()))
        }
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. }) => {
            (EGRESS_DENIED_STATUS, GatewayEgressBody::Complete(Vec::new()))
        }
        Err(_) => (EGRESS_UNAVAILABLE_STATUS, GatewayEgressBody::Complete(Vec::new())),
    };
    let (body, stream_length, upgrade_accept) = match body {
        GatewayEgressBody::WebSocket { accept, sender, receiver } => {
            if status != EGRESS_WEBSOCKET_STATUS
                || accept.len() != EGRESS_WEBSOCKET_ACCEPT_BYTES
                || !accept
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
            {
                return Err(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol));
            }
            *lock(&flow.duplex, &inner.description.session_id)? = Some(sender);
            (GatewayEgressBody::Streaming(receiver), EGRESS_WEBSOCKET_LENGTH, accept.into_bytes())
        }
        body @ GatewayEgressBody::Chunked(_) => (body, EGRESS_CHUNKED_LENGTH, Vec::new()),
        body => (body, EGRESS_STREAM_LENGTH, Vec::new()),
    };
    match body {
        GatewayEgressBody::WebSocket { .. } => {
            Err(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))
        }
        GatewayEgressBody::Complete(body) => {
            let length = u32::try_from(body.len())
                .map_err(|_| refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))?;
            let mut chunks = body.chunks(EGRESS_RESPONSE_CHUNK_BYTES);
            let mut first =
                Vec::with_capacity(EGRESS_RESPONSE_HEADER_BYTES + EGRESS_RESPONSE_CHUNK_BYTES);
            first.extend_from_slice(&status.to_be_bytes());
            first.extend_from_slice(&length.to_be_bytes());
            if let Some(chunk) = chunks.next() {
                first.extend_from_slice(chunk);
            }
            if !send_egress_stream_frame(inner, request_id, first, flow).await? {
                return Ok(());
            }
            for chunk in chunks {
                if !send_egress_stream_frame(inner, request_id, chunk.to_vec(), flow).await? {
                    return Ok(());
                }
            }
            Ok(())
        }
        GatewayEgressBody::Streaming(mut receiver) | GatewayEgressBody::Chunked(mut receiver) => {
            let mut first = Vec::with_capacity(EGRESS_RESPONSE_HEADER_BYTES);
            first.extend_from_slice(&status.to_be_bytes());
            first.extend_from_slice(&stream_length.to_be_bytes());
            first.extend_from_slice(&upgrade_accept);
            if !send_egress_stream_frame(inner, request_id, first, flow).await? {
                return Ok(());
            }
            let mut total = 0_usize;
            let mut stopped = inner.stopped_tx.subscribe();
            loop {
                if inner.stopping.load(Ordering::Acquire) || *stopped.borrow() {
                    return Ok(());
                }
                let Some(permit) = flow.reserve(&inner.description.session_id).await? else {
                    return Ok(());
                };
                let message = tokio::select! {
                    message = receiver.recv() => message,
                    () = flow.cancelled() => return Ok(()),
                    changed = stopped.changed() => {
                        if changed.is_err() || *stopped.borrow() {
                            return Ok(());
                        }
                        continue;
                    }
                };
                match message {
                    Some(Ok(Some(chunk))) if !chunk.is_empty() => {
                        total = match total.checked_add(chunk.len()) {
                            Some(length) if length <= MAX_EGRESS_STREAM_BYTES => length,
                            _ => {
                                send_egress_frame(inner, request_id, vec![EGRESS_STREAM_FAILED])
                                    .await?;
                                permit.forget();
                                record_egress_stream_failure(inner, response_host, flow).await?;
                                break;
                            }
                        };
                        let mut first_permit = Some(permit);
                        for part in chunk.chunks(EGRESS_RESPONSE_CHUNK_BYTES - 1) {
                            let mut payload = Vec::with_capacity(part.len() + 1);
                            payload.push(EGRESS_STREAM_DATA);
                            payload.extend_from_slice(part);
                            if let Some(permit) = first_permit.take() {
                                send_egress_frame(inner, request_id, payload).await?;
                                permit.forget();
                            } else if !send_egress_stream_frame(inner, request_id, payload, flow)
                                .await?
                            {
                                return Ok(());
                            }
                        }
                    }
                    Some(Ok(None)) => {
                        send_egress_frame(inner, request_id, vec![EGRESS_STREAM_END]).await?;
                        permit.forget();
                        break;
                    }
                    Some(Err(
                        error
                        @ Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed },
                    )) => {
                        send_egress_frame(inner, request_id, vec![EGRESS_STREAM_FAILED]).await?;
                        permit.forget();
                        return Err(
                            match record_egress_stream_failure(inner, response_host, flow).await {
                                Ok(()) => error,
                                Err(event_error) => error.with_cleanup(event_error),
                            },
                        );
                    }
                    Some(Ok(Some(_))) | Some(Err(_)) | None => {
                        send_egress_frame(inner, request_id, vec![EGRESS_STREAM_FAILED]).await?;
                        permit.forget();
                        record_egress_stream_failure(inner, response_host, flow).await?;
                        break;
                    }
                }
            }
            Ok(())
        }
    }
}

async fn record_egress_stream_failure(
    inner: &Arc<SessionInner>,
    host: &EgressHost,
    flow: &EgressFlow,
) -> Result<()> {
    inner
        .emit_egress(
            GatewayEgressDecision {
                host: host.clone(),
                verdict: GatewayEgressVerdict::Denied(EgressDenyReason::TransportFailed),
            },
            flow,
        )
        .await
        .map(|_| ())
}

async fn send_egress_stream_frame(
    inner: &Arc<SessionInner>,
    request_id: u64,
    payload: Vec<u8>,
    flow: &EgressFlow,
) -> Result<bool> {
    let Some(permit) = flow.reserve(&inner.description.session_id).await? else {
        return Ok(false);
    };
    send_egress_frame(inner, request_id, payload).await?;
    permit.forget();
    Ok(true)
}

async fn send_egress_frame(
    inner: &Arc<SessionInner>,
    request_id: u64,
    payload: Vec<u8>,
) -> Result<()> {
    let transport = Arc::clone(&inner.services.transport);
    let id = inner.description.session_id.clone();
    let request_inner = Arc::clone(inner);
    let mut addressed = Vec::with_capacity(EGRESS_REQUEST_ID_BYTES + payload.len());
    addressed.extend_from_slice(&request_id.to_be_bytes());
    addressed.extend_from_slice(&payload);
    let failed_id = id.clone();
    tokio::time::timeout(
        EGRESS_WRITE_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            let _guard = lock(&request_inner.egress_send_lock, &id)?;
            transport.send(GuestFrame::new(
                GuestChannel::Egress,
                id,
                request_inner.nonce,
                request_inner.next_sequence()?,
                addressed,
                FrameLimits::default(),
            )?)
        }),
    )
    .await
    .map_err(|_| refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled))?
    .map_err(|_| failed(MicroVmStage::Egress, &failed_id))?
    .map_err(|_| refused(MicroVmStage::Egress, MicroVmRefusal::EgressSocketStalled))
}

fn forward_cli_event(inner: &SessionInner, event: SessionEvent) -> Result<()> {
    let bytes = match &event {
        SessionEvent::Stdout { bytes, .. } | SessionEvent::Stderr { bytes, .. } => {
            u64::try_from(bytes.as_slice().len())
                .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?
        }
        SessionEvent::OutputTruncated { .. } => 0,
        _ => return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
    };
    let mut stopped = inner.stopped_tx.subscribe();
    if inner.stopping.load(Ordering::Acquire) || *stopped.borrow() {
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    let permits = inner.runtime.block_on(async {
        tokio::select! {
            permits = inner.event_tx.reserve_many(OUTPUT_EVENT_RESERVATION + 1) => permits
                .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id)),
            _ = stopped.changed() => Err(failed(MicroVmStage::Stream, &inner.description.session_id)),
        }
    })?;
    let _guard = lock(&inner.event_lock, &inner.description.session_id)?;
    if inner.stopping.load(Ordering::Acquire) {
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    let previous = inner
        .output_bytes
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| total.checked_add(bytes))
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    if previous.checked_add(bytes).is_none_or(|total| total > inner.limits.output_bytes) {
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    let sequence = inner.next_sequence()?;
    let event = match event {
        SessionEvent::Stdout { bytes, .. } => SessionEvent::Stdout { sequence, bytes },
        SessionEvent::Stderr { bytes, .. } => SessionEvent::Stderr { sequence, bytes },
        SessionEvent::OutputTruncated { dropped_bytes, .. } => {
            SessionEvent::OutputTruncated { sequence, dropped_bytes }
        }
        _ => return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
    };
    let mut permits = permits;
    let permit = permits
        .next()
        .ok_or_else(|| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    permit.send(event);
    Ok(())
}

fn accept_output(inner: &SessionInner, frame: GuestFrame) -> Result<()> {
    let _event_guard = lock(&inner.event_lock, &inner.description.session_id)?;
    if inner.stopping.load(Ordering::Acquire) {
        return Ok(());
    }
    lock(&inner.validator, &inner.description.session_id)?.accept(&frame)?;
    if frame.channel() == GuestChannel::Control {
        let exit: GuestExit = serde_json::from_slice(frame.payload())
            .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?;
        if matches!(
            exit,
            GuestExit::Lost
                | GuestExit::Failed { .. }
                | GuestExit::HostRejected { .. }
                | GuestExit::Refused { .. }
                | GuestExit::SubscriptionRefreshFailed
        ) {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let mut recorded = lock(&inner.exit, &inner.description.session_id)?;
        if recorded.is_some() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        *recorded = Some(exit);
        return Ok(());
    }
    if !matches!(frame.channel(), GuestChannel::Stdio(StdioChannel::Stdout | StdioChannel::Stderr))
    {
        return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
    }
    let bytes = u64::try_from(frame.payload().len())
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    let charged_bytes = bytes.max(EMPTY_FRAME_CHARGE_BYTES);
    let previous = inner
        .output_bytes
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |total| total.checked_add(charged_bytes))
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    let total = previous
        .checked_add(charged_bytes)
        .ok_or_else(|| failed(MicroVmStage::Stream, &inner.description.session_id))?;
    if total > inner.limits.output_bytes
        || (!frame.payload().is_empty() && inner.event_tx.capacity() <= OUTPUT_EVENT_RESERVATION)
    {
        let sequence = inner.next_sequence()?;
        let event = if frame.payload().is_empty() {
            SessionEvent::OutputFrameLimitExceeded { sequence }
        } else {
            SessionEvent::OutputTruncated { sequence, dropped_bytes: bytes }
        };
        inner
            .event_tx
            .try_send(event)
            .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))?;
        return Err(failed(MicroVmStage::Stream, &inner.description.session_id));
    }
    if frame.payload().is_empty() {
        return Ok(());
    }
    let event_bytes = EventBytes::try_from(frame.payload().to_vec())?;
    let sequence = inner.next_sequence()?;
    let event = match frame.channel() {
        GuestChannel::Stdio(StdioChannel::Stdout) => {
            SessionEvent::Stdout { sequence, bytes: event_bytes }
        }
        GuestChannel::Stdio(StdioChannel::Stderr) => {
            SessionEvent::Stderr { sequence, bytes: event_bytes }
        }
        _ => return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
    };
    inner
        .event_tx
        .try_send(event)
        .map_err(|_| failed(MicroVmStage::Stream, &inner.description.session_id))
}

fn bounded_guest_mcp_exchange(inner: &Arc<SessionInner>, frame: GuestFrame) -> Result<GuestFrame> {
    let transport = Arc::clone(&inner.services.transport);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let exchange = std::thread::Builder::new()
        .spawn(move || {
            let _ = sender.send(transport.exchange_bounded(frame, GUEST_MCP_EXCHANGE_TIMEOUT));
        })
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ServerLaunchRejected })?;
    let result = receiver.recv_timeout(GUEST_MCP_EXCHANGE_TIMEOUT);
    if result.is_err() {
        inner.stopping.store(true, Ordering::Release);
        let _ = inner.services.transport.abort_exchange();
    }
    exchange
        .join()
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ServerLaunchRejected })?;
    result.map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::TimedOut })?
}

fn revoke_guest_mcp_server(inner: &Arc<SessionInner>, server_id: &str) -> Result<()> {
    let id = &inner.description.session_id;
    let mut payload = GUEST_MCP_REVOKE_COMMAND.to_vec();
    payload.extend_from_slice(server_id.as_bytes());
    let frame = GuestFrame::new(
        GuestChannel::Control,
        id.clone(),
        inner.nonce,
        inner.next_sequence()?,
        payload,
        FrameLimits::default(),
    )?;
    let expected_sequence = frame
        .sequence()
        .checked_add(OUTPUT_SEQUENCE_STEP)
        .ok_or_else(|| failed(MicroVmStage::Stream, id))?;
    let reply = bounded_guest_mcp_exchange(inner, frame)?;
    let mut expected_reply = GUEST_MCP_REVOKED_REPLY.to_vec();
    expected_reply.extend_from_slice(server_id.as_bytes());
    if reply.channel() != GuestChannel::Control
        || reply.session_id() != id
        || reply.nonce() != &inner.nonce
        || reply.sequence() != expected_sequence
        || reply.payload() != expected_reply
    {
        return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
    }
    Ok(())
}

async fn stop_inner(inner: &Arc<SessionInner>, grace: Duration) -> Result<TeardownReport> {
    stop_inner_with_failure(inner, grace, false).await
}

async fn stop_inner_with_failure(
    inner: &Arc<SessionInner>,
    grace: Duration,
    failure: bool,
) -> Result<TeardownReport> {
    let _guard = inner.stop_lock.lock().await;
    let id = &inner.description.session_id;
    if let Some(report) = lock(&inner.report, id)?.as_ref() {
        return report_result(report.clone());
    }
    let traffic = inner.traffic_lock.lock().await;
    let server_ids: Vec<String> = lock(&inner.guest_mcp_servers, id)?.iter().cloned().collect();
    let mut guest_mcp_revocation_failed = false;
    for server_id in server_ids {
        if revoke_guest_mcp_server(inner, &server_id).is_err() {
            guest_mcp_revocation_failed = true;
        } else {
            lock(&inner.guest_mcp_servers, id)?.remove(&server_id);
        }
    }
    inner.stopping.store(true, Ordering::Release);
    let mut residue = Vec::new();
    if guest_mcp_revocation_failed {
        residue.push(residue_step(ResidueKind::Socket, id, GUEST_MCP_RESIDUE));
    }
    let profile_cli = lock(&inner.profile_cli, id)?.clone();
    if let Some(cli) = &profile_cli {
        let sequence = inner.next_sequence()?;
        if revoke_profile(&inner.services, id, inner.nonce, cli, sequence).await.is_err() {
            residue.push(residue_step(ResidueKind::Socket, id, PROFILE_RESIDUE));
        }
    }
    if inner.services.gateway.revoke(id).is_err() {
        residue.push(residue_step(ResidueKind::Socket, id, GATEWAY_RESIDUE));
    }
    let mut stdin_send_failed = false;
    if !inner.stdin_closed.load(Ordering::Acquire) {
        let transport = Arc::clone(&inner.services.transport);
        let closed = match inner.next_sequence() {
            Ok(sequence) => tokio::time::timeout(
                CONTROL_STOP_SEND_TIMEOUT,
                tokio::task::spawn_blocking(move || transport.close_stdin(sequence)),
            )
            .await
            .map_err(|_| failed(MicroVmStage::Stop, id))
            .and_then(|result| result.map_err(|_| failed(MicroVmStage::Stop, id)))
            .and_then(|result| result),
            Err(error) => Err(error),
        };
        stdin_send_failed = closed.is_err();
        if !stdin_send_failed {
            inner.stdin_closed.store(true, Ordering::Release);
        }
    }
    let exit_frame = inner.next_sequence().and_then(|sequence| {
        GuestFrame::new(
            GuestChannel::Control,
            id.clone(),
            inner.nonce,
            sequence,
            CONTROL_EXIT.to_vec(),
            FrameLimits::default(),
        )
    });
    let exit_send_failed = match exit_frame {
        Ok(frame) => {
            let transport = Arc::clone(&inner.services.transport);
            let sent = tokio::time::timeout(
                CONTROL_STOP_SEND_TIMEOUT,
                tokio::task::spawn_blocking(move || transport.send(frame)),
            )
            .await
            .map_err(|_| failed(MicroVmStage::Stop, id))
            .and_then(|result| result.map_err(|_| failed(MicroVmStage::Stop, id)))
            .and_then(|result| result);
            sent.is_err()
        }
        Err(_) => true,
    };
    drop(traffic);
    let transport_closed = inner.services.transport.close(id).is_ok();
    let state = if failure {
        if inner
            .services
            .records
            .transition(id.clone(), MicroVmState::Ready, MicroVmState::Failed)
            .await
            .is_err()
        {
            residue.push(residue_item(ResidueKind::Record, id));
        }
        MicroVmState::Failed
    } else {
        MicroVmState::Ready
    };
    if inner.services.records.transition(id.clone(), state, MicroVmState::Stopping).await.is_err() {
        residue.push(residue_item(ResidueKind::Record, id));
    }
    let backend = Arc::clone(&inner.backend);
    let backend_exit = tokio::task::spawn_blocking(move || stop_backend(&backend, grace))
        .await
        .map_err(|_| failed(MicroVmStage::Stop, id))
        .and_then(|result| result);
    let guest_stopped = backend_exit.is_ok();
    let worktree_scan_guard = inner.worktree_scan_lock.write().await;
    if !transport_closed {
        residue.push(residue_item(ResidueKind::Socket, id));
    }
    if !guest_stopped && stdin_send_failed {
        residue.push(residue_step(ResidueKind::Socket, id, STDIN_RESIDUE));
    }
    if !guest_stopped && exit_send_failed {
        residue.push(residue_step(ResidueKind::Socket, id, EXIT_REQUEST_RESIDUE));
    }
    #[cfg(target_os = "macos")]
    let cleanup_permitted =
        persist_backend_exit(inner.services.records.as_ref(), id, guest_stopped, &mut residue)
            .await;
    #[cfg(not(target_os = "macos"))]
    let cleanup_permitted = backend_processes_exited(&backend_exit);
    if cleanup_permitted {
        lock(&inner.artifacts, id)?.take();
        release_base_view_lease(id);
        let worktree_valid =
            lock(&inner.share, id)?.as_ref().is_some_and(|share| share.revalidate().is_ok());
        if !worktree_valid
            || git_engine::reconcile_microvm_worktree_gitdir(&inner.worktree_path).is_err()
        {
            residue.push(residue_item(ResidueKind::Overlay, id));
        }
    }
    match &backend_exit {
        Ok(_) => {}
        Err(Error::MicroVmTeardown { residue: items, .. }) => {
            if items.is_empty() {
                residue.push(residue_item(ResidueKind::VmProcess, id));
            } else {
                residue.extend(items.clone());
            }
        }
        Err(_) => {
            residue.push(residue_item(ResidueKind::VmProcess, id));
            residue.push(residue_item(ResidueKind::VirtioFsProcess, id));
        }
    }
    let (overlay_removed, mounts_released, scratch_usage) = if cleanup_permitted {
        let scratch = lock(&inner.scratch, id)?.take();
        let scratch_usage = match scratch.as_ref() {
            Some(layer) => scratch_usage(layer.used_bytes()),
            None => ScratchUsage::NotMeasured,
        };
        let overlay_removed = match scratch {
            Some(scratch) => match scratch.discard() {
                Ok(items) => {
                    let clean = items.is_empty();
                    residue.extend(items);
                    clean
                }
                Err(_) => {
                    residue.push(residue_item(ResidueKind::Overlay, id));
                    false
                }
            },
            None => true,
        };
        let mounts_released = {
            let mut held = lock(&inner.share, id)?;
            let released =
                held.as_mut().and_then(Arc::get_mut).is_some_and(|share| share.release().is_ok());
            if released {
                held.take();
            }
            released
        };
        if !mounts_released {
            residue.push(residue_item(ResidueKind::Mount, id));
        }
        (overlay_removed, mounts_released, scratch_usage)
    } else {
        residue.push(residue_item(ResidueKind::Overlay, id));
        residue.push(residue_item(ResidueKind::Mount, id));
        (false, false, ScratchUsage::NotMeasured)
    };
    drop(worktree_scan_guard);
    let outcome = match lock(&inner.exit, id)?.as_ref() {
        Some(exit) => exit.clone(),
        None => match backend_exit {
            Ok(exit) => exit,
            Err(_) => GuestExit::Lost,
        },
    };
    if lock(&inner.diagnostic_failure, id)?.is_some() {
        residue.push(residue_item(ResidueKind::Record, id));
    }
    if inner.emit_exit(outcome).is_err() {
        residue.push(residue_item(ResidueKind::Socket, id));
    }
    if inner.services.records.residue(id.clone(), residue.clone()).await.is_err() {
        residue.push(residue_item(ResidueKind::Record, id));
    }
    let mut report = TeardownReport {
        session_id: id.clone(),
        scratch_usage,
        guest_stopped,
        sidecars_reaped: guest_stopped,
        mounts_released,
        overlay_removed,
        residue,
    };
    if clean(&report)
        && inner
            .services
            .records
            .transition(id.clone(), MicroVmState::Stopping, MicroVmState::Stopped)
            .await
            .is_err()
    {
        report.residue.push(residue_item(ResidueKind::Record, id));
        if inner.services.records.residue(id.clone(), report.residue.clone()).await.is_err() {
            report.residue.push(residue_item(ResidueKind::Record, id));
        }
    }
    *lock(&inner.report, id)? = Some(report.clone());
    inner.stopped_tx.send_replace(true);
    report_result(report)
}

fn report_result(report: TeardownReport) -> Result<TeardownReport> {
    if clean(&report) {
        Ok(report)
    } else {
        Err(Error::MicroVmTeardown { session_id: report.session_id, residue: report.residue })
    }
}

#[cfg(not(target_os = "macos"))]
fn backend_processes_exited(result: &Result<GuestExit>) -> bool {
    match result {
        Ok(_) => true,
        Err(Error::MicroVmTeardown { residue, .. }) => {
            !residue.is_empty()
                && !residue.iter().any(|item| {
                    matches!(item.kind, ResidueKind::VmProcess | ResidueKind::VirtioFsProcess)
                })
        }
        Err(_) => false,
    }
}

fn stop_backend(backend: &BackendHandle, grace: Duration) -> Result<GuestExit> {
    let exit = backend.stop(grace)?;
    #[cfg(target_os = "macos")]
    if backend.in_process_vm_active()? {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stop,
            reason: MicroVmRefusal::InsufficientIsolation,
        });
    }
    Ok(exit)
}

#[cfg(target_os = "macos")]
async fn persist_backend_exit(
    records: &dyn SessionRecords,
    id: &MicroVmSessionId,
    stopped: bool,
    residue: &mut Vec<TeardownResidue>,
) -> bool {
    if !stopped {
        return false;
    }
    match record_backend_exited(records, id).await {
        Ok(()) => true,
        Err(_) => {
            residue.push(residue_item(ResidueKind::Record, id));
            false
        }
    }
}

#[cfg(target_os = "macos")]
async fn record_backend_exited(records: &dyn SessionRecords, id: &MicroVmSessionId) -> Result<()> {
    let record = records.record(id.clone()).await?.ok_or_else(|| failed(MicroVmStage::Stop, id))?;
    if record.process_identity == format!("{RECORD_IDENTITY_PREFIX}{id}") {
        return Ok(());
    }
    let mut identity = macos_recovery_identity(&record, id)?;
    identity.backend_exited = true;
    let stopped = serde_json::to_string(&identity).map_err(|_| failed(MicroVmStage::Stop, id))?;
    records.process_exited(id.clone(), record.process_identity, stopped).await
}

fn clean(report: &TeardownReport) -> bool {
    report.guest_stopped
        && report.sidecars_reaped
        && report.mounts_released
        && report.overlay_removed
        && report.residue.is_empty()
}

fn discard_unstarted(scratch: ScratchLayer) -> Result<()> {
    let id = scratch.session_id().clone();
    let residue = scratch.discard()?;
    if residue.is_empty() {
        Ok(())
    } else {
        Err(Error::MicroVmTeardown { session_id: id, residue })
    }
}

async fn stop_without_record_state(
    id: &MicroVmSessionId,
    backend: Option<Arc<BackendHandle>>,
) -> Result<()> {
    if let Some(backend) = backend {
        let session_id = id.clone();
        tokio::task::spawn_blocking(move || stop_backend(&backend, DEFAULT_STOP_GRACE))
            .await
            .map_err(|_| failed(MicroVmStage::Stop, &session_id))??;
    }
    #[cfg(target_os = "macos")]
    {
        let session_id = id.clone();
        tokio::task::spawn_blocking(move || super::macos::stop_failed_boot(&session_id))
            .await
            .map_err(|_| failed(MicroVmStage::Stop, id))??;
    }
    Ok(())
}

impl StartupGuard {
    async fn fail_start(
        self,
        scratch: ScratchLayer,
        backend: Option<&Arc<BackendHandle>>,
        mut share: Option<WorktreeShare>,
        state: MicroVmState,
        mut residue: Vec<TeardownResidue>,
        cancelled: bool,
    ) -> Result<()> {
        let id = &self.id;
        let services = &self.services;
        let transport = Arc::clone(&services.transport);
        let close = tokio::time::timeout(
            CONTROL_STOP_SEND_TIMEOUT,
            tokio::task::spawn_blocking(move || {
                transport.close_stdin(OUTPUT_SEQUENCE_START + OUTPUT_SEQUENCE_STEP)
            }),
        )
        .await
        .map_err(|_| failed(MicroVmStage::Stop, id))
        .and_then(|result| result.map_err(|_| failed(MicroVmStage::Stop, id)))
        .and_then(|result| result);
        let stdin_send_failed = close.is_err();
        let transport_closed = services.transport.close(id).is_ok();
        if services.records.transition(id.clone(), state, MicroVmState::Failed).await.is_err() {
            residue.push(residue_item(ResidueKind::Record, id));
        }
        if cancelled {
            residue.push(residue_step(ResidueKind::Record, id, "startup-cancelled"));
        } else if services
            .records
            .transition(id.clone(), MicroVmState::Failed, MicroVmState::Stopping)
            .await
            .is_err()
        {
            residue.push(residue_item(ResidueKind::Record, id));
        }
        let mut backend_stopped = backend.is_none();
        #[cfg(not(target_os = "macos"))]
        let mut backend_exited = backend.is_none();
        #[cfg(target_os = "macos")]
        if backend.is_none() {
            let session_id = id.clone();
            let stopped =
                tokio::task::spawn_blocking(move || super::macos::stop_failed_boot(&session_id))
                    .await;
            if !matches!(stopped, Ok(Ok(_))) {
                backend_stopped = false;
                residue.push(residue_item(ResidueKind::VmProcess, id));
            }
        }
        if let Some(backend) = backend {
            let backend = Arc::clone(backend);
            let stopped =
                tokio::task::spawn_blocking(move || stop_backend(&backend, DEFAULT_STOP_GRACE))
                    .await
                    .map_err(|_| failed(MicroVmStage::Stop, id))
                    .and_then(|result| result);
            #[cfg(not(target_os = "macos"))]
            {
                backend_exited = backend_processes_exited(&stopped);
            }
            match stopped {
                Ok(_) => backend_stopped = true,
                Err(Error::MicroVmTeardown { residue: items, .. }) => {
                    if items.is_empty() {
                        residue.push(residue_item(ResidueKind::VmProcess, id));
                    } else {
                        residue.extend(items);
                    }
                }
                Err(_) => residue.push(residue_item(ResidueKind::VmProcess, id)),
            }
        }
        if !transport_closed {
            residue.push(residue_item(ResidueKind::Socket, id));
        }
        if !backend_stopped && stdin_send_failed {
            residue.push(residue_step(ResidueKind::Socket, id, STDIN_RESIDUE));
        }
        #[cfg(target_os = "macos")]
        let cleanup_permitted =
            persist_backend_exit(services.records.as_ref(), id, backend_stopped, &mut residue)
                .await;
        #[cfg(not(target_os = "macos"))]
        let cleanup_permitted = backend_exited;
        if !cleanup_permitted {
            retain_base_view_lease(id, self.base_view_lease.clone());
        }
        if cleanup_permitted {
            if !matches!(share.as_mut().map(WorktreeShare::discard_unstarted), Some(Ok(()))) {
                residue.push(residue_item(ResidueKind::Overlay, id));
            }
            match scratch.discard() {
                Ok(items) => residue.extend(items),
                Err(_) => residue.push(residue_item(ResidueKind::Overlay, id)),
            }
        } else {
            residue.push(residue_item(ResidueKind::Overlay, id));
        }
        services.records.residue(id.clone(), residue.clone()).await?;
        if cancelled && residue.len() == CLEAN_CANCELLATION_RESIDUE_COUNT {
            return Ok(());
        }
        if residue.is_empty() && !cancelled {
            services
                .records
                .transition(id.clone(), MicroVmState::Stopping, MicroVmState::Stopped)
                .await?;
            Ok(())
        } else {
            Err(Error::MicroVmTeardown { session_id: id.clone(), residue })
        }
    }
}

fn residue_item(kind: ResidueKind, id: &MicroVmSessionId) -> TeardownResidue {
    TeardownResidue { kind, identifier: id.as_str().to_owned() }
}

fn residue_step(kind: ResidueKind, id: &MicroVmSessionId, step: &str) -> TeardownResidue {
    TeardownResidue { kind, identifier: format!("{id}:{step}") }
}

fn lock<'a, T>(mutex: &'a Mutex<T>, id: &MicroVmSessionId) -> Result<std::sync::MutexGuard<'a, T>> {
    mutex.lock().map_err(|_| failed(MicroVmStage::Stop, id))
}

fn verify_profile_ack(
    frame: &GuestFrame,
    id: &MicroVmSessionId,
    nonce: &[u8; HOST_NONCE_BYTES],
    prefix: &[u8],
    cli: &str,
    request_sequence: u64,
) -> Result<()> {
    if frame.channel() != GuestChannel::Control
        || frame.session_id() != id
        || frame.nonce() != nonce
        || frame.payload().len() != prefix.len() + cli.len()
        || !frame.payload().starts_with(prefix)
        || &frame.payload()[prefix.len()..] != cli.as_bytes()
        || frame.sequence() != request_sequence + OUTPUT_SEQUENCE_STEP
    {
        return Err(refused(MicroVmStage::Handshake, MicroVmRefusal::InvalidGuestProtocol));
    }
    Ok(())
}

async fn revoke_profile(
    services: &SessionServices,
    id: &MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    cli: &str,
    sequence: u64,
) -> Result<()> {
    let frame = GuestFrame::new(
        GuestChannel::Control,
        id.clone(),
        nonce,
        sequence,
        profile_control_payload(CONTROL_PROFILE_REVOKE, cli),
        FrameLimits::default(),
    )?;
    let transport = Arc::clone(&services.transport);
    let expected_id = id.clone();
    let reply = tokio::time::timeout(
        PROFILE_REVOKE_TIMEOUT,
        tokio::task::spawn_blocking(move || transport.exchange(frame)),
    )
    .await
    .map_err(|_| failed(MicroVmStage::Stop, &expected_id))?
    .map_err(|_| failed(MicroVmStage::Stop, &expected_id))??;
    verify_profile_ack(&reply, id, &nonce, CONTROL_PROFILE_REVOKED, cli, sequence)?;
    services.records.profile_revoked(id.clone()).await
}

fn profile_control_payload(prefix: &[u8], cli: &str) -> Vec<u8> {
    let mut payload = Vec::with_capacity(prefix.len() + cli.len());
    payload.extend_from_slice(prefix);
    payload.extend_from_slice(cli.as_bytes());
    payload
}

pub fn guest_subscription_command(
    command: &GuestCommandSpec,
    cli: &str,
) -> Result<GuestCommandSpec> {
    let (key, path, allowed): (&str, &str, &[&str]) = match cli {
        CODEX_CLI => {
            (CODEX_HOME_KEY, CODEX_GUEST_PROFILE, &[CODEX_HOME_KEY, GUEST_EGRESS_ACCOUNT_KEY])
        }
        CLAUDE_CLI => (
            CLAUDE_CONFIG_DIR_KEY,
            CLAUDE_GUEST_PROFILE,
            &[CLAUDE_CONFIG_DIR_KEY, GUEST_EGRESS_ACCOUNT_KEY, ANTHROPIC_BASE_URL_KEY],
        ),
        _ => {
            return Err(refused(
                MicroVmStage::Preflight,
                MicroVmRefusal::InvalidGuestLaunchEnvironment,
            ));
        }
    };
    let reference = launch_descriptor(&command.input, &command.stdin)?;
    let actual = command.environment.iter().map(|(name, _)| name.as_str()).collect::<BTreeSet<_>>();
    let mut expected = allowed.iter().copied().collect::<BTreeSet<_>>();
    if let Some(reference) = &reference {
        expected.insert(STAGED_CONFLICT_BUNDLE_PATH_ENV);
        if !command.environment.iter().any(|(name, value)| {
            name == STAGED_CONFLICT_BUNDLE_PATH_ENV && value == &reference.path
        }) {
            return Err(refused(
                MicroVmStage::Preflight,
                MicroVmRefusal::InvalidGuestLaunchEnvironment,
            ));
        }
    }
    if command.environment.len() != expected.len() || actual != expected {
        return Err(refused(
            MicroVmStage::Preflight,
            MicroVmRefusal::InvalidGuestLaunchEnvironment,
        ));
    }
    let refresh_account = if cli == CODEX_CLI {
        let account = command
            .environment
            .iter()
            .find(|(name, _)| name == GUEST_EGRESS_ACCOUNT_KEY)
            .map(|(_, value)| value)
            .ok_or_else(|| {
                refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
            })?;
        Some(AccountId::try_from(account.to_owned()).map_err(|_| {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
        })?)
    } else {
        None
    };
    let mut guest = command.clone();
    guest.environment.retain(|(name, _)| name.as_str() != GUEST_EGRESS_ACCOUNT_KEY);
    for (name, value) in &mut guest.environment {
        if name.as_str() == key {
            *value = path.to_owned();
        }
    }
    if let Some(account) = refresh_account {
        guest.environment.push((
            CODEX_REFRESH_TOKEN_URL_KEY.to_owned(),
            format!("{CODEX_REFRESH_GUEST_ROUTE}/{}/oauth/token", account.as_str()),
        ));
    }
    if cli == CODEX_CLI {
        guest
            .environment
            .push((CODEX_CA_CERTIFICATE_KEY.to_owned(), CODEX_GUEST_CA_CERTIFICATE.to_owned()));
    }
    Ok(guest)
}

fn append_guest_launch_arguments(
    command: &mut GuestCommandSpec,
    arguments: &[String],
) -> Result<()> {
    if command.program == CODEX_PROGRAM {
        if !command.arguments.last().is_some_and(|argument| argument == CODEX_STDIN_ARGUMENT) {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol));
        }
        let position = command.arguments.len() - 1;
        command.arguments.splice(position..position, arguments.iter().cloned());
    } else {
        command.arguments.extend(arguments.iter().cloned());
    }
    Ok(())
}

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

fn failed(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone(), cause: None }
}

pub struct NativeSessionBackend;

fn verify_session_artifacts(
    artifacts: &SessionArtifacts,
    architecture: shared_types::microvm::GuestArchitecture,
    manifest_digest: &str,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    let _ = architecture;
    #[cfg(target_os = "macos")]
    if artifacts.sidecar_directory.is_some() || artifacts.runtime_directory.as_os_str().is_empty() {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    verify_file_hex(&artifacts.manifest, manifest_digest, artifacts.manifest_bytes, true)?;
    verify_file_digest(&artifacts.kernel, artifacts.kernel_sha256, artifacts.kernel_bytes)?;
    verify_file_digest(
        &artifacts.base_disk,
        artifacts.base_disk_sha256,
        artifacts.base_disk_bytes,
    )?;
    #[cfg(target_os = "linux")]
    {
        let directory = artifacts
            .sidecar_directory
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        let digest = artifacts
            .sidecar_digest
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        verify_file_hex(&directory.join(SIDECAR_MANIFEST), digest, MAX_MANIFEST_BYTES, false)
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
        super::linux::LinuxSidecars::resolve_with_owner_policy(
            directory,
            architecture,
            artifacts.sidecar_owner_policy,
        )?;
    }
    Ok(())
}

impl SessionBackend for NativeSessionBackend {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()> {
        spec.artifacts
            .verify(spec.description.architecture, spec.description.guest_manifest_sha256())
    }

    fn verify_host(&self, spec: &SessionSpec) -> Result<()> {
        let host = shared_types::microvm::host_guest_architecture()
            .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture))?;
        if spec.description.architecture != host {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        #[cfg(target_os = "macos")]
        super::macos::check_virtualization_entitlement()?;
        #[cfg(target_os = "linux")]
        super::linux::LinuxHost::check_kvm(&super::linux::RealLinuxHost)?;
        Ok(())
    }

    fn verify_sandbox(&self, _spec: &SessionSpec) -> Result<()> {
        #[cfg(target_os = "linux")]
        super::linux::LinuxHost::check_user_namespace(&super::linux::RealLinuxHost)?;
        Ok(())
    }

    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle> {
        #[cfg(target_os = "macos")]
        let launch_started = Instant::now();
        share.revalidate_for_mount()?;
        let plan = spec.prepare_device_plan(share, scratch)?;
        #[cfg(target_os = "linux")]
        {
            let directory =
                spec.artifacts.sidecar_directory.as_ref().ok_or_else(|| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar)
                })?;
            let sidecars = super::linux::LinuxSidecars::resolve_with_owner_policy(
                directory,
                spec.description.architecture,
                spec.artifacts.sidecar_owner_policy,
            )?;
            super::backend::start_linux(&plan, &sidecars, &spec.artifacts.runtime_directory)
        }
        #[cfg(target_os = "macos")]
        {
            super::backend::start_macos(&plan, launch_started)
        }
    }

    fn recover(&self, record: &MicroVmRecord, _attempt: RunAttempt) -> Result<TeardownReport> {
        let id = &record.session.session_id;
        if record.run_fence == 0 {
            return Err(Error::MicroVmTeardown {
                session_id: id.clone(),
                residue: vec![
                    residue_item(ResidueKind::Record, id),
                    residue_item(ResidueKind::Overlay, id),
                ],
            });
        }
        if record.session.state == MicroVmState::Preparing {
            let launched = record.process_identity != format!("{RECORD_IDENTITY_PREFIX}{id}");
            if launched {
                #[cfg(target_os = "macos")]
                if !macos_process_exited(record, id)? {
                    return Err(macos_unproven_process(id));
                }
                #[cfg(not(target_os = "macos"))]
                return recover_platform(record, id);
            }
            recover_recorded_worktree(record, launched)?;
            let mut residue = Vec::new();
            let scratch_usage = scratch_usage(ScratchLayer::recorded_used_bytes(
                id,
                Path::new(&record.scratch_path),
            ));
            residue.extend(
                ScratchLayer::reclaim_recorded(id, Path::new(&record.scratch_path)).map_err(
                    |_| Error::MicroVmTeardown {
                        session_id: id.clone(),
                        residue: vec![residue_item(ResidueKind::Overlay, id)],
                    },
                )?,
            );
            return report_result(TeardownReport {
                session_id: id.clone(),
                scratch_usage,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: residue.is_empty(),
                residue,
            });
        }
        recover_platform(record, id)
    }
}

pub fn native_virtualization_available() -> Result<()> {
    #[cfg(target_os = "macos")]
    super::macos::check_virtualization_entitlement()?;
    #[cfg(target_os = "linux")]
    {
        super::linux::LinuxHost::check_kvm(&super::linux::RealLinuxHost)?;
        super::linux::LinuxHost::check_user_namespace(&super::linux::RealLinuxHost)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn recover_platform(record: &MicroVmRecord, id: &MicroVmSessionId) -> Result<TeardownReport> {
    if !matches!(
        record.session.state,
        MicroVmState::Preparing
            | MicroVmState::Booting
            | MicroVmState::Ready
            | MicroVmState::Failed
            | MicroVmState::Stopping
    ) {
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::Record, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        });
    }
    let identity: PersistedRecoveryIdentity = serde_json::from_str(&record.process_identity)
        .map_err(|_| Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::Record, id),
                residue_item(ResidueKind::VmProcess, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        })?;
    if identity.session_id != id.as_str() || identity.run_fence != record.run_fence {
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::Record, id),
                residue_item(ResidueKind::VmProcess, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        });
    }
    let mut residue = match super::linux::recover_session(id, &identity.backend) {
        Ok(residue) => residue,
        Err(_) => vec![
            residue_item(ResidueKind::VmProcess, id),
            residue_item(ResidueKind::VirtioFsProcess, id),
            residue_item(ResidueKind::Socket, id),
        ],
    };
    let stopped = residue
        .iter()
        .all(|item| !matches!(item.kind, ResidueKind::VmProcess | ResidueKind::VirtioFsProcess));
    let runtime_removed = residue.iter().all(|item| item.kind != ResidueKind::Socket);
    let worktree_recovered = if stopped && runtime_removed {
        match recover_recorded_worktree(record, true) {
            Ok(()) => true,
            Err(Error::MicroVmTeardown { residue: items, .. }) => {
                residue.extend(items);
                false
            }
            Err(error) => return Err(error),
        }
    } else {
        false
    };
    let scratch_usage = if worktree_recovered {
        scratch_usage(ScratchLayer::recorded_used_bytes(id, Path::new(&record.scratch_path)))
    } else {
        ScratchUsage::NotMeasured
    };
    let overlay_removed = if worktree_recovered {
        match ScratchLayer::reclaim_recorded(id, Path::new(&record.scratch_path)) {
            Ok(items) => {
                let removed = items.is_empty();
                residue.extend(items);
                removed
            }
            Err(_) => {
                residue.push(residue_item(ResidueKind::Overlay, id));
                false
            }
        }
    } else {
        if !residue.iter().any(|item| item.kind == ResidueKind::Overlay) {
            residue.push(residue_item(ResidueKind::Overlay, id));
        }
        false
    };
    report_result(TeardownReport {
        session_id: id.clone(),
        scratch_usage,
        guest_stopped: stopped,
        sidecars_reaped: stopped,
        mounts_released: stopped,
        overlay_removed,
        residue,
    })
}

#[cfg(target_os = "macos")]
fn macos_unproven_process(id: &MicroVmSessionId) -> Error {
    Error::MicroVmTeardown {
        session_id: id.clone(),
        residue: vec![
            residue_item(ResidueKind::Record, id),
            residue_item(ResidueKind::VmProcess, id),
            residue_item(ResidueKind::Overlay, id),
        ],
    }
}

#[cfg(target_os = "macos")]
fn macos_recovery_identity(
    record: &MicroVmRecord,
    id: &MicroVmSessionId,
) -> Result<PersistedRecoveryIdentity> {
    let identity: PersistedRecoveryIdentity =
        serde_json::from_str(&record.process_identity).map_err(|_| macos_unproven_process(id))?;
    if identity.session_id != id.as_str() || identity.run_fence != record.run_fence {
        return Err(macos_unproven_process(id));
    }
    Ok(identity)
}

#[cfg(target_os = "macos")]
fn macos_process_exited(record: &MicroVmRecord, id: &MicroVmSessionId) -> Result<bool> {
    let identity = macos_recovery_identity(record, id)?;
    if identity.backend_exited {
        return Ok(true);
    }
    macos_backend_process_exited(&identity.backend, id)
}

#[cfg(target_os = "macos")]
fn macos_backend_process_exited(identity: &str, id: &MicroVmSessionId) -> Result<bool> {
    if let Some(pid) = identity.strip_prefix(MACOS_PROCESS_IDENTITY_PREFIX) {
        let pid = pid.parse::<libc::pid_t>().map_err(|_| macos_unproven_process(id))?;
        if pid <= 0 {
            return Err(macos_unproven_process(id));
        }
        return legacy_macos_process_exited(pid, id);
    }
    process_identity_live_json(identity).map(|live| !live).map_err(|_| macos_unproven_process(id))
}

#[cfg(all(target_os = "macos", feature = "test-support"))]
pub fn macos_backend_process_exited_for_test(
    identity: &str,
    id: &MicroVmSessionId,
) -> Result<bool> {
    macos_backend_process_exited(identity, id)
}

#[cfg(all(target_os = "macos", feature = "test-support"))]
pub fn live_process_identity_for_test() -> WorkerResult<String> {
    current_process_identity_json()
}

#[cfg(target_os = "macos")]
fn legacy_macos_process_exited(pid: libc::pid_t, id: &MicroVmSessionId) -> Result<bool> {
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if length <= 0 {
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return Ok(true);
        }
        return Err(macos_unproven_process(id));
    }
    let path =
        std::ffi::CStr::from_bytes_until_nul(&path).map_err(|_| macos_unproven_process(id))?;
    let observed = Path::new(std::ffi::OsStr::from_bytes(path.to_bytes()));
    let name = observed.file_name().ok_or_else(|| macos_unproven_process(id))?;
    Ok(!MACOS_HOST_BINARY_NAMES.iter().any(|host| name == std::ffi::OsStr::new(*host)))
}

#[cfg(target_os = "macos")]
fn recover_platform(record: &MicroVmRecord, id: &MicroVmSessionId) -> Result<TeardownReport> {
    if !matches!(
        record.session.state,
        MicroVmState::Booting | MicroVmState::Ready | MicroVmState::Failed | MicroVmState::Stopping
    ) || !macos_process_exited(record, id)?
    {
        return Err(macos_unproven_process(id));
    }
    let mut residue = Vec::new();
    let worktree_recovered = match recover_recorded_worktree(record, true) {
        Ok(()) => true,
        Err(Error::MicroVmTeardown { residue: items, .. }) => {
            residue.extend(items);
            false
        }
        Err(error) => return Err(error),
    };
    let scratch_usage = if worktree_recovered {
        scratch_usage(ScratchLayer::recorded_used_bytes(id, Path::new(&record.scratch_path)))
    } else {
        ScratchUsage::NotMeasured
    };
    let overlay_removed = if worktree_recovered {
        match ScratchLayer::reclaim_recorded(id, Path::new(&record.scratch_path)) {
            Ok(items) => {
                let removed = items.is_empty();
                residue.extend(items);
                removed
            }
            Err(_) => {
                residue.push(residue_item(ResidueKind::Overlay, id));
                false
            }
        }
    } else {
        false
    };
    report_result(TeardownReport {
        session_id: id.clone(),
        scratch_usage,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed,
        residue,
    })
}

fn recover_recorded_worktree(record: &MicroVmRecord, started: bool) -> Result<()> {
    let id = &record.session.session_id;
    git_engine::recover_agent_worktree_microvm_gitdir(
        &record.worktree_identity,
        record.session.run_id,
        started,
    )
    .map_err(|error| match error {
        Error::WorktreeStagedDeletionFailed { staging_path, .. } => Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::Overlay,
                identifier: staging_path.display().to_string(),
            }],
        },
        error => Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::Overlay,
                identifier: format!("{id}: {error}"),
            }],
        },
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn recover_platform(_record: &MicroVmRecord, id: &MicroVmSessionId) -> Result<TeardownReport> {
    Err(Error::MicroVmTeardown {
        session_id: id.clone(),
        residue: vec![
            residue_item(ResidueKind::VmProcess, id),
            residue_item(ResidueKind::Overlay, id),
        ],
    })
}

fn verify_file_digest(path: &Path, expected: [u8; SHA256_BYTES], bytes: u64) -> Result<()> {
    let mut file = open_artifact(path)?;
    let metadata = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    if !valid_artifact_metadata(&metadata, bytes) || metadata.len() != bytes {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    verify_open_artifact_digest(&mut file, path, expected, bytes)
}

#[cfg(target_os = "macos")]
fn verify_open_artifact_digest(
    file: &mut std::fs::File,
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    super::backend::verify_digest_cached(file, path, expected, bytes)
}

#[cfg(not(target_os = "macos"))]
fn verify_open_artifact_digest(
    file: &mut std::fs::File,
    _path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    super::backend::verify_digest(file, expected, bytes)
}

fn verify_file_hex(path: &Path, expected: &str, limit: u64, exact: bool) -> Result<()> {
    let mut file = open_artifact(path)?;
    let metadata = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    if !valid_artifact_metadata(&metadata, limit) || (exact && metadata.len() != limit) {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    let invalid = || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    let actual = read_bounded_sha256(&mut file, metadata.len(), limit).map_err(|_| invalid())?;
    if (exact && actual.bytes != limit) || actual.hex_digest() != expected {
        return Err(invalid());
    }
    Ok(())
}

fn open_artifact(path: &Path) -> Result<std::fs::File> {
    let invalid = || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    let mut components = path.components().peekable();
    if components.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    let mut directory = std::fs::File::from(
        open("/", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| invalid())?,
    );
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        let flags = if components.peek().is_some() {
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
        } else {
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC
        };
        let opened = std::fs::File::from(
            openat(&directory, name, flags, Mode::empty()).map_err(|_| invalid())?,
        );
        if components.peek().is_none() {
            return Ok(opened);
        }
        directory = opened;
    }
    Err(invalid())
}

fn valid_artifact_metadata(metadata: &std::fs::Metadata, max_bytes: u64) -> bool {
    metadata.is_file()
        && metadata.len() > 0
        && metadata.len() <= max_bytes
        && metadata.nlink() == SINGLE_LINK
        && (metadata.uid() == ROOT_UID || metadata.uid() == rustix::process::geteuid().as_raw())
}

pub struct NativeGuestTransport {
    control: Mutex<Option<Box<dyn VmStream>>>,
    egress: Mutex<Option<Box<dyn VmStream>>>,
    control_abort: Mutex<Option<OwnedFd>>,
    output_abort: Mutex<Option<OwnedFd>>,
    egress_abort: Mutex<Option<OwnedFd>>,
    peer: Mutex<Option<(MicroVmSessionId, [u8; HOST_NONCE_BYTES])>>,
    output_tx: mpsc::Sender<Result<GuestFrame>>,
    output_rx: tokio::sync::Mutex<mpsc::Receiver<Result<GuestFrame>>>,
    outbound_sequence: AtomicU64,
}

impl NativeGuestTransport {
    pub fn new() -> Self {
        let (output_tx, output_rx) = mpsc::channel(EVENT_QUEUE_CAPACITY);
        Self {
            control: Mutex::new(None),
            egress: Mutex::new(None),
            control_abort: Mutex::new(None),
            output_abort: Mutex::new(None),
            egress_abort: Mutex::new(None),
            peer: Mutex::new(None),
            output_tx,
            output_rx: tokio::sync::Mutex::new(output_rx),
            outbound_sequence: AtomicU64::new(OUTPUT_SEQUENCE_START),
        }
    }

    #[cfg(feature = "test-support")]
    pub fn install_abort_descriptor_for_test(
        &self,
        id: &MicroVmSessionId,
        descriptor: OwnedFd,
    ) -> Result<()> {
        *self.control_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))? = Some(descriptor);
        Ok(())
    }

    fn peer(&self) -> Result<(MicroVmSessionId, [u8; HOST_NONCE_BYTES])> {
        self.peer
            .lock()
            .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?
            .clone()
            .ok_or_else(|| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))
    }
}

impl Default for NativeGuestTransport {
    fn default() -> Self {
        Self::new()
    }
}

pub struct MicroVmRunner {
    architecture: shared_types::microvm::GuestArchitecture,
    manifest_digest: String,
    artifacts: SessionArtifacts,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
    egress_revision: u64,
    services: SessionServices,
    selected_cli_profile: Option<Arc<SelectedCliProfileLoader>>,
    layer_loader: Option<Arc<GuestLayerLoader>>,
    limits_loader: Option<Arc<dyn Fn() -> Result<ResourceLimits> + Send + Sync>>,
    base_view_lease_loader: Option<Arc<BaseViewLeaseLoader>>,
}

pub type BaseViewLeaseLoader =
    dyn Fn() -> Result<Arc<dyn std::any::Any + Send + Sync>> + Send + Sync;

pub type SelectedCliProfileLoader = dyn Fn(
        AgentRunId,
        Option<AccountId>,
    ) -> Pin<Box<dyn Future<Output = Result<SelectedCliProfile>> + Send>>
    + Send
    + Sync;
pub type GuestLayerLoader =
    dyn Fn(&str) -> Pin<Box<dyn Future<Output = Result<GuestLayerDisk>> + Send>> + Send + Sync;

impl MicroVmRunner {
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }

    pub fn new(
        architecture: shared_types::microvm::GuestArchitecture,
        manifest_digest: String,
        artifacts: SessionArtifacts,
        scratch_root: ScratchRoot,
        limits: ResourceLimits,
        egress_revision: u64,
        services: SessionServices,
    ) -> Result<Self> {
        if egress_revision == 0 {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
        }
        let _ = SessionDescription::new(
            AgentRunId::generate()?,
            IsolationClass::MicroVm,
            architecture,
            manifest_digest.clone(),
        )?;
        Ok(Self {
            architecture,
            manifest_digest,
            artifacts,
            scratch_root,
            limits,
            egress_revision,
            services,
            selected_cli_profile: None,
            layer_loader: None,
            limits_loader: None,
            base_view_lease_loader: None,
        })
    }

    pub fn with_layer_loader(mut self, loader: Arc<GuestLayerLoader>) -> Self {
        self.layer_loader = Some(loader);
        self
    }

    pub fn with_selected_cli_profile(mut self, loader: Arc<SelectedCliProfileLoader>) -> Self {
        self.selected_cli_profile = Some(loader);
        self
    }

    pub fn with_limits_loader(
        mut self,
        loader: Arc<dyn Fn() -> Result<ResourceLimits> + Send + Sync>,
    ) -> Self {
        self.limits_loader = Some(loader);
        self
    }

    pub fn with_base_view_lease_loader(mut self, loader: Arc<BaseViewLeaseLoader>) -> Self {
        self.base_view_lease_loader = Some(loader);
        self
    }
}

struct RunnerVmHandle {
    session: Arc<MicroVmSession>,
    guest_mcp: Option<GuestMcpRun>,
    status: watch::Receiver<RunnerLiveness>,
    events: Mutex<Option<SessionEvents>>,
}

impl MicroVmBackendHandle for RunnerVmHandle {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.session.inner.backend.console_tail()
    }

    fn recorded_exit(&self) -> Result<Option<GuestExit>> {
        let inner = &self.session.inner;
        Ok(lock(&inner.exit, &inner.description.session_id)?.clone())
    }

    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let inner = Arc::clone(&self.session.inner);
        Box::pin(async move {
            if inner.stopping.load(Ordering::Acquire)
                || lock(&inner.report, &inner.description.session_id)?.is_some()
            {
                return Ok(false);
            }
            let probe_inner = Arc::clone(&inner);
            let live = tokio::task::spawn_blocking(move || probe_inner.backend.probe_liveness())
                .await
                .map_err(|_| failed(MicroVmStage::Boot, &inner.description.session_id))??;
            Ok(live && !inner.stopping.load(Ordering::Acquire))
        })
    }

    fn send_inbox_doorbell(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> AgentRunFuture<()> {
        let session = Arc::clone(&self.session);
        Box::pin(async move { session.send_inbox_doorbell(run_id, fence, revision).await })
    }

    fn open_host_mcp_channel(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<McpHostChannel> {
        let session = Arc::clone(&self.session);
        Box::pin(async move { session.open_host_mcp_channel(run_id, fence, RELAY_PORT).await })
    }
    fn session_id(&self) -> MicroVmSessionId {
        self.session.description().session_id.clone()
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.clone()
    }

    fn take_events(&self) -> Result<SessionEvents> {
        self.events
            .lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.session.description().session_id))?
            .take()
            .ok_or_else(|| failed(MicroVmStage::Stream, &self.session.description().session_id))
    }

    fn cancel(&self) {
        let inner = Arc::clone(&self.session.inner);
        self.session.inner.runtime.spawn(async move {
            let _ = stop_inner(&inner, DEFAULT_STOP_GRACE).await;
        });
    }

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let inner = Arc::clone(&self.session.inner);
        let guest_mcp = self.guest_mcp.clone();
        Box::pin(async move {
            let report = stop_inner(&inner, DEFAULT_STOP_GRACE).await;
            if lock(&inner.report, &inner.description.session_id)?.is_some()
                && let Some(run) = guest_mcp
            {
                run.clear_after_teardown()?;
            }
            report
        })
    }
}

fn environment_setup_task(
    command: &AgentEnvironmentCommand,
    runtime: Duration,
    path: Option<&str>,
    stage: &str,
) -> Result<GuestTask> {
    let executable = if command.executable.starts_with('/') {
        PathBuf::from(&command.executable)
    } else {
        Path::new(ENVIRONMENT_GUEST_BIN).join(&command.executable)
    };
    task_protocol::supported_executable(&executable)
        .map_err(|_| Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported })?;
    let mut environment = match path {
        Some(value) => vec![(OsString::from(ENVIRONMENT_PATH_KEY), OsString::from(value))],
        None => Vec::new(),
    };
    environment.push((OsString::from(ENVIRONMENT_STAGE_KEY), OsString::from(stage)));
    let profile = WorkerProcessProfile::new(
        executable,
        command.args.iter().map(OsString::from).collect(),
        environment,
    )
    .map_err(|_| Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported })?;
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: runtime.min(ENVIRONMENT_SETUP_RUNTIME),
            termination_grace: ENVIRONMENT_SETUP_STOP_WINDOW,
            drain_deadline: ENVIRONMENT_SETUP_STOP_WINDOW,
            output_updates: crate::MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .map(GuestTask::for_environment_setup)
    .map_err(|_| Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported })
}

async fn stop_after_launch_failure(session: &MicroVmSession, primary: Error) -> Error {
    match session.stop(DEFAULT_STOP_GRACE).await {
        Ok(_) => primary,
        Err(cleanup) => primary.with_cleanup(cleanup),
    }
}

fn environment_layer_path(layers: &[GuestLayerDisk], digests: &[String]) -> Result<Option<String>> {
    if digests.is_empty() {
        return Ok(None);
    }
    let mut paths = Vec::new();
    for digest in digests {
        let layer = layers
            .iter()
            .find(|layer| environment_layer_matches(layer, digest))
            .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })?;
        paths.push(format!("{ENVIRONMENT_LAYER_ROOT}/{}/bin", layer.name));
    }
    paths.push(ENVIRONMENT_GUEST_BIN.to_owned());
    Ok(Some(paths.join(ENVIRONMENT_PATH_SEPARATOR)))
}

fn environment_layer_matches(layer: &GuestLayerDisk, digest: &str) -> bool {
    let hash = layer.sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    digest == format!("{ENVIRONMENT_DIGEST_PREFIX}{hash}")
}

impl AgentRunner for MicroVmRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let architecture = self.architecture;
        let digest = self.manifest_digest.clone();
        let artifacts = self.artifacts.clone();
        let base_view_lease_loader = self.base_view_lease_loader.clone();
        let scratch_root = self.scratch_root.clone();
        let limits = self.limits;
        let limits_loader = self.limits_loader.clone();
        let revision = self.egress_revision;
        let services = self.services.clone().for_session();
        let selected_cli_profile = self.selected_cli_profile.clone();
        let layer_loader = self.layer_loader.clone();
        Box::pin(async move {
            let artifacts = match base_view_lease_loader {
                Some(loader) => {
                    let lease =
                        tokio::task::spawn_blocking(move || loader()).await.map_err(|_| {
                            refused(MicroVmStage::Artifact, MicroVmRefusal::RunnerUnavailable)
                        })??;
                    artifacts.with_base_view_lease(lease)
                }
                None => artifacts,
            };
            let limits = match limits_loader {
                Some(loader) => loader()?,
                None => limits,
            };
            context.input.validate()?;
            let crate::RunLaunch::Guest(guest_run) = &context.launch else {
                return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::MissingLaunchProfile));
            };
            let guest_launch = guest_run.profile.clone();
            let (guest_program, guest_cli_layer) = match guest_launch.program.as_str() {
                CODEX_CLI => (CODEX_PROGRAM, CODEX_CLI),
                CLAUDE_CLI => (CLAUDE_PROGRAM, CLAUDE_CLI_LAYER),
                _ => {
                    return Err(refused(
                        MicroVmStage::Preflight,
                        MicroVmRefusal::InvalidGuestProtocol,
                    ));
                }
            };
            let guest_environment = guest_launch
                .environment_names
                .iter()
                .map(|name| {
                    guest_run
                        .environment
                        .iter()
                        .find(|(key, _)| key.as_os_str() == std::ffi::OsStr::new(name.as_str()))
                        .cloned()
                        .ok_or_else(|| {
                            refused(
                                MicroVmStage::Preflight,
                                MicroVmRefusal::InvalidGuestLaunchEnvironment,
                            )
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            if context.account_lease.as_ref().is_some_and(|lease| lease.run_id != context.run_id) {
                return Err(Error::invalid_agent_run(InvalidRequestSite::AccountLeaseRunMismatch));
            }
            if context.required_isolation != IsolationClass::MicroVm {
                return Err(refused(
                    MicroVmStage::Preflight,
                    MicroVmRefusal::InsufficientIsolation,
                ));
            }
            if matches!(
                context.lane_launch.as_ref(),
                Some(LaneLaunch::ApiKey { .. } | LaneLaunch::Local { .. })
            ) {
                return Err(Error::AgentTooling {
                    reason: AgentToolingRejection::ModelUnavailable,
                });
            }
            let description = SessionDescription::new(
                context.run_id,
                IsolationClass::MicroVm,
                architecture,
                digest,
            )?;
            let run_id = context.run_id;
            let fence = context.lease_fence;
            let repository_identity = context.worktree.repository_id.clone();
            let worktree_path = context.worktree.canonical_path.clone();
            let admission = context.guest_mcp;
            let mut environment = context.environment;
            let restored_environment_key = context.restored_environment_key;
            let egress_account_id = context.egress_account_id;
            let mut spec = SessionSpec::new(
                description,
                fence,
                context.worktree,
                PathBuf::from(context.repository_path),
                artifacts,
                SessionCapacity::new(scratch_root, limits),
                revision,
            )?
            .with_egress_account_id(egress_account_id);
            if let Some(environment) = environment.as_ref() {
                spec = spec.with_network_policy(
                    environment.setup_network.clone(),
                    environment.agent_network.clone(),
                );
            }
            let mut guest_command;
            let mut deferred_profile = None;
            if let Some(LaneLaunch::Subscription(command)) = context.lane_launch.as_ref() {
                let loader = selected_cli_profile.as_ref().ok_or(Error::AgentTooling {
                    reason: AgentToolingRejection::ModelUnavailable,
                })?;
                let account = context.account_lease.as_ref().map(|lease| lease.account_id.clone());
                let profile = loader(context.run_id, account).await?;
                let expected_program = match profile.cli.as_str() {
                    CODEX_CLI => CODEX_PROGRAM,
                    CLAUDE_CLI => CLAUDE_PROGRAM,
                    _ => {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestProtocol,
                        ));
                    }
                };
                if command.program != expected_program || command.program != guest_program {
                    return Err(refused(
                        MicroVmStage::Preflight,
                        MicroVmRefusal::InvalidGuestProtocol,
                    ));
                }
                let mut command = guest_subscription_command(command, &profile.cli)?;
                append_guest_launch_arguments(&mut command, &guest_launch.arguments)?;
                for (name, value) in &guest_environment {
                    let name = name.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    let value = value.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    if command.environment.iter().any(|(key, _)| key == name) {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        ));
                    }
                    command.environment.push((name.to_owned(), value.to_owned()));
                }
                guest_command = command;
                if environment.as_ref().is_some_and(|plan| !plan.setup.is_empty()) {
                    deferred_profile = Some(profile);
                } else {
                    spec = spec.with_selected_cli_profile(profile);
                }
            } else {
                let model = context
                    .input
                    .provider_model()
                    .cloned()
                    .ok_or(Error::AgentRun { reason: AgentRunError::ModelRequired })?;
                let request = AgentLaunchRequest::new(
                    context.input.clone(),
                    vec![model.clone()],
                    Vec::new(),
                )?;
                let mut command = match guest_launch.program.as_str() {
                    CODEX_CLI => CodexDriver::new(model, None).guest_launch(&request)?,
                    CLAUDE_CLI => ClaudeCodeDriver::new(model).guest_launch(&request)?,
                    _ => {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestProtocol,
                        ));
                    }
                };
                append_guest_launch_arguments(&mut command, &guest_launch.arguments)?;
                for (name, value) in &guest_environment {
                    let name = name.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    let value = value.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    if command.environment.iter().any(|(key, _)| key == name) {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        ));
                    }
                    command.environment.push((name.to_owned(), value.to_owned()));
                }
                guest_command = command;
            }
            let bundle_descriptor = crate::conflict_delivery::launch_descriptor(
                &guest_command.input,
                &guest_command.stdin,
            )?;
            if let Some(bundle) = &bundle_descriptor {
                spec.physical_scratch_bytes =
                    crate::conflict_delivery::conflict_bundle_scratch_bytes(
                        limits.scratch_bytes,
                        bundle.bytes,
                    )?;
                ScratchQuota::new(spec.physical_scratch_bytes)?;
            }
            if environment.is_none()
                && !spec.artifacts.layers.iter().any(|layer| layer.name == guest_cli_layer)
            {
                let fetch = layer_loader.as_ref().ok_or_else(|| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::GuestLayerUnavailable)
                })?;
                let layer = fetch(guest_cli_layer).await.map_err(|_| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::GuestLayerUnavailable)
                })?;
                if layer.name != guest_cli_layer {
                    return Err(refused(
                        MicroVmStage::Artifact,
                        MicroVmRefusal::GuestLayerUnavailable,
                    ));
                }
                spec.artifacts.layers.push(layer);
            }
            let layer_path = if let Some(environment) = environment.as_ref() {
                if let Some(prepared) = environment.prepared_key.as_ref() {
                    spec.artifacts.layers.retain(|layer| {
                        prepared
                            .mounted_layers
                            .iter()
                            .any(|(name, digest)| layer.name == *name && layer.sha256 == *digest)
                    });
                }
                for digest in &environment.toolchain_layers {
                    if spec
                        .artifacts
                        .layers
                        .iter()
                        .any(|layer| environment_layer_matches(layer, digest))
                    {
                        continue;
                    }
                    let fetch = layer_loader.as_ref().ok_or(Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    let layer = fetch(digest).await.map_err(|_| Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    if !environment_layer_matches(&layer, digest)
                        || spec.artifacts.layers.iter().any(|existing| existing.name == layer.name)
                    {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::EnvironmentLayerUnavailable,
                        });
                    }
                    spec.artifacts.layers.push(layer);
                }
                for (name, digest) in &environment.cli_layers {
                    if spec.artifacts.layers.iter().any(|layer| {
                        layer.name == *name && environment_layer_matches(layer, digest)
                    }) {
                        continue;
                    }
                    let fetch = layer_loader.as_ref().ok_or(Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    let layer = fetch(name).await.map_err(|_| Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    if layer.name != *name
                        || !environment_layer_matches(&layer, digest)
                        || spec.artifacts.layers.iter().any(|existing| existing.name == layer.name)
                    {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::EnvironmentLayerUnavailable,
                        });
                    }
                    spec.artifacts.layers.push(layer);
                }
                if let Some(LaneLaunch::Subscription(command)) = context.lane_launch.as_ref() {
                    let required = match command.program {
                        CODEX_PROGRAM => CODEX_CLI,
                        CLAUDE_PROGRAM => CLAUDE_CLI_LAYER,
                        _ => {
                            return Err(Error::AgentRun {
                                reason: AgentRunError::EnvironmentLayerUnavailable,
                            });
                        }
                    };
                    if !spec.artifacts.layers.iter().any(|layer| layer.name == required) {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::EnvironmentLayerUnavailable,
                        });
                    }
                }
                environment_layer_path(&spec.artifacts.layers, &environment.toolchain_layers)?
            } else {
                None
            };
            if let Some(plan) = environment.take() {
                let mounted = spec
                    .artifacts
                    .layers
                    .iter()
                    .map(|layer| (layer.name.clone(), layer.sha256))
                    .collect::<Vec<_>>();
                if let Some(prepared) = plan.prepared_key.as_ref() {
                    prepared.verify(architecture, spec.artifacts.image_digest(), &mounted)?;
                    environment = Some(plan);
                } else {
                    environment = Some(plan.with_guest_artifacts(
                        architecture,
                        spec.artifacts.image_digest(),
                        &mounted,
                    )?);
                }
            }
            if let Some(plan) = environment.as_ref() {
                plan.ensure_setup_cache_capacity(limits.scratch_bytes)?;
            }
            let cache_environment = environment
                .as_ref()
                .is_some_and(|plan| spec.physical_scratch_bytes <= plan.cache.budget_bytes());
            environment =
                environment.map(|plan| plan.with_scratch_capacity(spec.physical_scratch_bytes));
            if let Some(path) = layer_path.as_ref() {
                guest_command.environment.retain(|(name, _)| name.as_str() != ENVIRONMENT_PATH_KEY);
                guest_command.environment.push((ENVIRONMENT_PATH_KEY.to_owned(), path.clone()));
            }
            let setup_required = match environment.as_ref() {
                Some(environment) => {
                    environment.setup_required(restored_environment_key.as_ref())?
                }
                None => false,
            };
            let setup_tasks = match environment.as_ref() {
                Some(environment) if !environment.setup.is_empty() => {
                    let stage = environment.staged_directory_name()?;
                    environment
                        .setup
                        .iter()
                        .map(|command| {
                            environment_setup_task(
                                command,
                                limits.runtime,
                                layer_path.as_deref(),
                                stage,
                            )
                        })
                        .collect::<Result<Vec<_>>>()?
                }
                _ => Vec::new(),
            };
            let restore_requested = cache_environment && !setup_required;
            if restore_requested
                && let Some(environment) = environment.as_ref()
                && !environment.setup.is_empty()
            {
                let selected = restored_environment_key.ok_or(Error::AgentRun {
                    reason: AgentRunError::EnvironmentRestoreUnavailable,
                })?;
                spec = spec.with_restored_environment(Arc::clone(&environment.cache), selected);
            }
            let attempt = context.attempt;
            spec = spec.with_launch_fence(context.launch_fence);
            let (session, events) = MicroVmSession::start(spec, services).await?;
            let setup_skipped =
                restore_requested && (setup_tasks.is_empty() || session.restored_environment);
            let session = Arc::new(session);
            if let Some(environment) = environment.as_ref() {
                for task in setup_tasks.iter().filter(|_| !setup_skipped) {
                    match session.run_guest_task(task).await {
                        Ok(result) if result.exit_code == 0 => {}
                        Ok(_) => {
                            let primary =
                                Error::AgentRun { reason: AgentRunError::EnvironmentSetupFailed };
                            return Err(stop_after_launch_failure(&session, primary).await);
                        }
                        Err(error) => {
                            let primary = if matches!(
                                error.root_cause(),
                                Error::MicroVmRefused {
                                    reason: MicroVmRefusal::GuestTaskTimedOut,
                                    ..
                                }
                            ) {
                                let timeout = Error::AgentRun {
                                    reason: AgentRunError::EnvironmentSetupTimedOut,
                                };
                                match error {
                                    Error::PrimaryCleanup { cleanup, .. } => {
                                        timeout.with_cleanup(*cleanup)
                                    }
                                    _ => timeout,
                                }
                            } else {
                                error
                            };
                            return Err(stop_after_launch_failure(&session, primary).await);
                        }
                    }
                }
                if !setup_skipped
                    && !setup_tasks.is_empty()
                    && cache_environment
                    && let Err(error) = session
                        .publish_environment(
                            Arc::clone(&environment.cache),
                            environment.snapshot_key.clone(),
                        )
                        .await
                {
                    return Err(stop_after_launch_failure(&session, error).await);
                }
                if !setup_skipped
                    && let Err(error) = environment.cache.record_setup(&environment.snapshot_key)
                {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
                if let Err(error) = environment
                    .cache
                    .record_setup_decision(&environment.snapshot_key, setup_skipped)
                {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
                if let Err(error) = session
                    .switch_network_policy(&environment.setup_network, &environment.agent_network)
                {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
            }
            if let Some(profile) = deferred_profile
                && let Err(error) = session.install_profile(profile).await
            {
                session.stop(DEFAULT_STOP_GRACE).await?;
                return Err(error);
            }
            let guest_mcp = if let Some(admission) = admission {
                let vm: Arc<dyn GuestMcpVm> = session.clone();
                let run = match GuestMcpRun::new(
                    run_id,
                    fence,
                    repository_identity,
                    admission.grant.configuration_digest().to_owned(),
                    worktree_path,
                    vm,
                ) {
                    Ok(run) => run,
                    Err(error) => {
                        session.stop(DEFAULT_STOP_GRACE).await?;
                        return Err(error);
                    }
                };
                if let Err(error) = prepare_guest_servers(
                    &run,
                    &admission.effective,
                    &admission.activations,
                    &admission.grant,
                ) {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
                Some(run)
            } else {
                None
            };
            let environment_overlay =
                environment.as_ref().is_some_and(|plan| !plan.setup.is_empty());
            if let Err(error) = session.launch_cli(guest_command, environment_overlay).await {
                return Err(stop_after_launch_failure(&session, error).await);
            }
            let handle = session.into_run_handle_with_guest(events, attempt, guest_mcp)?;
            Ok(handle)
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        let records = Arc::clone(&self.services.records);
        let backend = Arc::clone(&self.services.backend);
        Box::pin(async move {
            let unsettled = records.unsettled().await?;
            let matching: Vec<_> = unsettled
                .into_iter()
                .filter(|record| record.session.run_id == run_id && record.run_fence == fence.get())
                .collect();
            if matching.is_empty() {
                return Ok(Some(RunnerStopProof::process_identity_stopped(run_id, attempt, fence)));
            }
            let mut residue = Vec::new();
            let mut first_id = None;
            let mut identity_recorded = true;
            for record in matching {
                identity_recorded &=
                    serde_json::from_str::<PersistedRecoveryIdentity>(&record.process_identity)
                        .is_ok();
                if first_id.is_none() {
                    first_id = Some(record.session.session_id.clone());
                }
                let recovery_backend = Arc::clone(&backend);
                let recovery_record = record.clone();
                let recovered = tokio::task::spawn_blocking(move || {
                    recovery_backend.recover(&recovery_record, attempt)
                })
                .await
                .map_err(|_| failed(MicroVmStage::Reconcile, &record.session.session_id))
                .and_then(|result| result);
                match recovered {
                    Ok(report) if clean(&report) => {
                        release_base_view_lease(&record.session.session_id);
                        records.residue(record.session.session_id.clone(), Vec::new()).await?;
                        if record.session.state != MicroVmState::Stopping {
                            let current = if matches!(
                                record.session.state,
                                MicroVmState::Preparing | MicroVmState::Booting
                            ) {
                                records
                                    .transition(
                                        record.session.session_id.clone(),
                                        record.session.state,
                                        MicroVmState::Failed,
                                    )
                                    .await?;
                                MicroVmState::Failed
                            } else {
                                record.session.state
                            };
                            records
                                .transition(
                                    record.session.session_id.clone(),
                                    current,
                                    MicroVmState::Stopping,
                                )
                                .await?;
                        }
                    }
                    Ok(report) => {
                        let mut items = report.residue;
                        retain_recorded_residue(&mut items, &record.residue);
                        if items.is_empty() {
                            items.push(residue_item(
                                ResidueKind::Record,
                                &record.session.session_id,
                            ));
                        }
                        records.residue(record.session.session_id.clone(), items.clone()).await?;
                        residue.extend(items);
                    }
                    Err(Error::MicroVmTeardown { residue: items, .. }) => {
                        let mut items = items;
                        retain_recorded_residue(&mut items, &record.residue);
                        if items.is_empty() {
                            items.push(residue_item(
                                ResidueKind::Record,
                                &record.session.session_id,
                            ));
                        }
                        records.residue(record.session.session_id.clone(), items.clone()).await?;
                        residue.extend(items);
                    }
                    Err(error) => return Err(error),
                }
            }
            if residue.is_empty() {
                Ok(identity_recorded
                    .then(|| RunnerStopProof::process_identity_stopped(run_id, attempt, fence)))
            } else {
                let id = first_id.ok_or_else(|| Error::AgentRun {
                    reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() },
                })?;
                Err(Error::MicroVmTeardown { session_id: id, residue })
            }
        })
    }

    fn complete_recovery(&self, proof: RunnerStopProof) -> AgentRunFuture<()> {
        let records = Arc::clone(&self.services.records);
        Box::pin(async move {
            let unsettled = records.unsettled().await?;
            for record in unsettled.into_iter().filter(|record| {
                record.session.run_id == proof.run_id()
                    && record.run_fence == proof.fence().get()
                    && record.session.state == MicroVmState::Stopping
            }) {
                records
                    .transition(
                        record.session.session_id,
                        MicroVmState::Stopping,
                        MicroVmState::Stopped,
                    )
                    .await?;
            }
            Ok(())
        })
    }
}

fn retain_recorded_residue(items: &mut Vec<TeardownResidue>, recorded: &[TeardownResidue]) {
    for item in recorded {
        if !items.contains(item) {
            items.push(item.clone());
        }
    }
}

fn guest_stream_descriptor(stream: &dyn VmStream) -> Option<RawFd> {
    guest_stream_fd(stream).map(|descriptor| descriptor.as_raw_fd())
}

fn guest_stream_fd(stream: &dyn VmStream) -> Option<BorrowedFd<'_>> {
    if let Some(socket) = stream.as_any().downcast_ref::<std::os::unix::net::UnixStream>() {
        Some(socket.as_fd())
    } else {
        stream.as_any().downcast_ref::<std::fs::File>().map(|file| file.as_fd())
    }
}

pub fn clear_idle_read_timeout(
    stream: &dyn VmStream,
    id: &MicroVmSessionId,
    stage: MicroVmStage,
) -> Result<()> {
    let descriptor = guest_stream_descriptor(stream).ok_or_else(|| failed(stage, id))?;
    let no_timeout = libc::timeval { tv_sec: 0, tv_usec: 0 };
    let configured = unsafe {
        libc::setsockopt(
            descriptor,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const no_timeout).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if configured != 0 {
        return Err(failed(stage, id));
    }
    Ok(())
}

impl GuestTransport for NativeGuestTransport {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake> {
        let mut control = connect_session_stream(backend, &description.session_id)?;
        let mut greeting = Vec::with_capacity(
            CONTROL_HELLO.len()
                + description.guest_manifest_sha256().len()
                + mount_identity.sha256.len(),
        );
        greeting.extend_from_slice(CONTROL_HELLO);
        greeting.extend_from_slice(description.guest_manifest_sha256().as_bytes());
        greeting.extend_from_slice(mount_identity.sha256.as_bytes());
        let hello = GuestFrame::new(
            GuestChannel::Control,
            description.session_id.clone(),
            *nonce,
            OUTPUT_SEQUENCE_STEP,
            greeting,
            FrameLimits::default(),
        )?;
        control
            .write_all(&hello.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        let reply = read_handshake_frame_bounded(
            control.as_mut(),
            &description.session_id,
            CLI_ACK_DEADLINE,
        )?;
        if reply.channel() != GuestChannel::Control
            || reply.session_id() != &description.session_id
            || reply.nonce() != nonce
            || reply.sequence() != OUTPUT_SEQUENCE_START
        {
            return Err(refused(MicroVmStage::Handshake, MicroVmRefusal::InvalidGuestProtocol));
        }
        let handshake = GuestHandshake::decode(reply.payload())?;
        let descriptor = guest_stream_descriptor(control.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Handshake, &description.session_id))?;
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let abort = rustix::io::dup(borrowed)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        *self
            .control_abort
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? = Some(abort);
        *self
            .control
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? = Some(control);
        *self
            .peer
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? =
            Some((description.session_id.clone(), *nonce));
        let mut output = backend.connect_vsock(RELAY_PORT)?;
        let output_registration = GuestFrame::new(
            GuestChannel::Control,
            description.session_id.clone(),
            *nonce,
            OUTPUT_SEQUENCE_STEP,
            CONTROL_OUTPUT_REGISTRATION.to_vec(),
            FrameLimits::default(),
        )?;
        output
            .write_all(&output_registration.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        read_output_ready_bounded(output.as_mut(), &description.session_id, nonce)?;
        clear_idle_read_timeout(output.as_ref(), &description.session_id, MicroVmStage::Handshake)?;
        let descriptor = guest_stream_descriptor(output.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Handshake, &description.session_id))?;
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let abort = rustix::io::dup(borrowed)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        *self
            .output_abort
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? = Some(abort);
        let output_tx = self.output_tx.clone();
        std::thread::Builder::new()
            .name(OUTPUT_READER_NAME.to_owned())
            .spawn(move || {
                loop {
                    let frame = GuestFrame::read_from(&mut output, FrameLimits::default());
                    let failed = frame.is_err();
                    if output_tx.blocking_send(frame).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        Ok(handshake)
    }

    fn send(&self, frame: GuestFrame) -> Result<()> {
        let (id, nonce) = self.peer()?;
        if frame.session_id() != &id || frame.nonce() != &nonce {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        self.outbound_sequence.fetch_max(frame.sequence(), Ordering::AcqRel);
        let bytes = frame.encode(if frame.channel() == GuestChannel::Egress {
            FrameLimits::egress()
        } else {
            FrameLimits::default()
        })?;
        if frame.channel() == GuestChannel::Egress {
            let mut egress = self.egress.lock().map_err(|_| failed(MicroVmStage::Egress, &id))?;
            return egress
                .as_mut()
                .ok_or_else(|| failed(MicroVmStage::Egress, &id))?
                .write_all(&bytes)
                .map_err(|_| failed(MicroVmStage::Egress, &id));
        }
        let mut control = self.control.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        control
            .as_mut()
            .ok_or_else(|| failed(MicroVmStage::Stream, &id))?
            .write_all(&bytes)
            .map_err(|_| failed(MicroVmStage::Stream, &id))
    }

    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame> {
        let (id, nonce) = self.peer()?;
        if frame.session_id() != &id || frame.nonce() != &nonce {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let bytes = frame.encode(FrameLimits::default())?;
        let mut control = self.control.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let stream = control.as_mut().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        stream.write_all(&bytes).map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let reply = GuestFrame::read_from(stream, FrameLimits::default())?;
        if reply.channel() != GuestChannel::Control
            || reply.session_id() != &id
            || reply.nonce() != &nonce
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(reply)
    }

    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame> {
        let (id, _) = self.peer()?;
        let control = self.control.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let stream = control.as_ref().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let descriptor = guest_stream_descriptor(stream.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let timeval = libc::timeval {
            tv_sec: timeout.as_secs().try_into().map_err(|_| failed(MicroVmStage::Stream, &id))?,
            tv_usec: u64::from(timeout.subsec_micros())
                .try_into()
                .map_err(|_| failed(MicroVmStage::Stream, &id))?,
        };
        for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
            let result = unsafe {
                libc::setsockopt(
                    descriptor,
                    libc::SOL_SOCKET,
                    option,
                    (&raw const timeval).cast(),
                    std::mem::size_of::<libc::timeval>() as libc::socklen_t,
                )
            };
            if result != 0 {
                return Err(failed(MicroVmStage::Stream, &id));
            }
        }
        drop(control);
        self.exchange(frame)
    }

    fn abort_exchange(&self) -> Result<()> {
        let (id, _) = self.peer()?;
        let abort = self.control_abort.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let descriptor = abort.as_ref().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let result = unsafe { libc::shutdown(descriptor.as_raw_fd(), libc::SHUT_RDWR) };
        if result != 0 {
            return Err(failed(MicroVmStage::Stream, &id));
        }
        Ok(())
    }

    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        Box::pin(async move {
            self.output_rx
                .lock()
                .await
                .recv()
                .await
                .ok_or_else(|| refused(MicroVmStage::Stream, MicroVmRefusal::GuestStreamClosed))?
        })
    }

    fn close_stdin(&self, sequence: u64) -> Result<()> {
        let peer = self
            .peer
            .lock()
            .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?
            .clone();
        let Some((id, nonce)) = peer else {
            return Ok(());
        };
        self.send(GuestFrame::new(
            GuestChannel::Control,
            id,
            nonce,
            sequence,
            CONTROL_STDIN_CLOSED.to_vec(),
            FrameLimits::default(),
        )?)
    }

    fn close(&self, id: &MicroVmSessionId) -> Result<()> {
        let control_abort =
            self.control_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        let output_abort =
            self.output_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        let egress_abort =
            self.egress_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        let mut shutdown_failed = false;
        for descriptor in [control_abort, output_abort, egress_abort].into_iter().flatten() {
            if unsafe { libc::shutdown(descriptor.as_raw_fd(), libc::SHUT_RDWR) } != 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotConnected
            {
                shutdown_failed = true;
            }
        }
        self.control.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        self.egress.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        if shutdown_failed {
            return Err(failed(MicroVmStage::Stop, id));
        }
        Ok(())
    }

    fn open_mcp(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>> {
        let (id, nonce) = self.peer()?;
        let mut stream = backend.connect_vsock(RELAY_PORT)?;
        let sequence = self
            .outbound_sequence
            .fetch_add(OUTPUT_SEQUENCE_STEP, Ordering::AcqRel)
            .checked_add(OUTPUT_SEQUENCE_STEP)
            .ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let frame = GuestFrame::new(
            GuestChannel::Mcp,
            id.clone(),
            nonce,
            sequence,
            hello.to_vec(),
            FrameLimits::default(),
        )?;
        stream
            .write_all(&frame.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Stream, &id))?;
        Ok(stream)
    }

    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()> {
        let started = Instant::now();
        let mut stream = loop {
            match backend.connect_vsock(EGRESS_PORT) {
                Ok(stream) => break stream,
                Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })
                    if started.elapsed() < TASK_CONNECT_WAIT =>
                {
                    std::thread::sleep(TASK_CONNECT_POLL);
                }
                Err(error) => return Err(error),
            }
        };
        let bootstrap = GuestFrame::new(
            GuestChannel::Control,
            session.clone(),
            nonce,
            OUTPUT_SEQUENCE_STEP,
            capability.to_vec(),
            FrameLimits::default(),
        )?;
        stream
            .write_all(&bootstrap.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Egress, session))?;
        clear_idle_read_timeout(stream.as_ref(), session, MicroVmStage::Egress)?;
        let descriptor = guest_stream_descriptor(stream.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Egress, session))?;
        let timeout = libc::timeval {
            tv_sec: EGRESS_WRITE_TIMEOUT
                .as_secs()
                .try_into()
                .map_err(|_| failed(MicroVmStage::Egress, session))?,
            tv_usec: u64::from(EGRESS_WRITE_TIMEOUT.subsec_micros())
                .try_into()
                .map_err(|_| failed(MicroVmStage::Egress, session))?,
        };
        if unsafe {
            libc::setsockopt(
                descriptor,
                libc::SOL_SOCKET,
                libc::SO_SNDTIMEO,
                (&raw const timeout).cast(),
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        } != 0
        {
            return Err(failed(MicroVmStage::Egress, session));
        }
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let abort = rustix::io::dup(borrowed).map_err(|_| failed(MicroVmStage::Egress, session))?;
        *self.egress_abort.lock().map_err(|_| failed(MicroVmStage::Egress, session))? = Some(abort);
        let mut reader =
            stream.try_clone_stream().map_err(|_| failed(MicroVmStage::Egress, session))?;
        *self.egress.lock().map_err(|_| failed(MicroVmStage::Egress, session))? = Some(stream);
        let sender = self.output_tx.clone();
        std::thread::Builder::new()
            .name(EGRESS_READER_NAME.to_owned())
            .spawn(move || {
                loop {
                    let frame = GuestFrame::read_from(&mut reader, FrameLimits::egress());
                    let failed = frame.is_err();
                    if sender.blocking_send(frame).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|_| failed(MicroVmStage::Egress, session))?;
        Ok(())
    }
}
