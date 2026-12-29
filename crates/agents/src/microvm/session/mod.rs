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
    HostPredicate, MicroVmRefusal, MicroVmSessionId, MicroVmStage, ModelKeyRefusal, Result,
};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
use shared_types::microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestExit, MAX_EGRESS_BODY_BYTES, MicroVmState,
    ScratchUsage, SessionDescription, SessionEvent, TeardownReport, TeardownResidue,
    read_bounded_sha256,
};
use shared_types::user_guest_layer::UserLayerAttachment;
use store::{
    AgentEnvironmentCache, MicroVmRecord, NewMicroVmRecord, SelectedAgentEnvironmentSnapshot,
    SqlStore,
};
use tokio::sync::{Semaphore, mpsc, watch};

use crate::cli_driver::{
    ANTHROPIC_BASE_URL_KEY, ANTIGRAVITY_FILES_KEY, ANTIGRAVITY_FILES_READ, ANTIGRAVITY_FILES_WRITE,
    ANTIGRAVITY_MCP_KEY, ANTIGRAVITY_PROGRAM, AgentCliDriver, AgentLaunchRequest, CLAUDE_ENV_KEY,
    CODEX_ENV_KEY, CODEX_STDIN_ARGUMENT, ClaudeCodeDriver, CodexDriver, GUEST_EGRESS_ACCOUNT_KEY,
    GUEST_KEY_PLACEHOLDER, GuestStdinMode,
};
use crate::conflict_delivery::{STAGED_CONFLICT_BUNDLE_PATH_ENV, launch_descriptor};
use crate::guest_mcp::{GuestMcpLaunch, GuestMcpRun, GuestMcpVm, prepare_guest_servers};
#[cfg(target_os = "macos")]
use crate::process::{current_process_identity_json, process_identity_live_json};
use crate::{
    AgentEnvironmentCommand, AgentRunFuture, AgentRunner, GuestCommandSpec, LaneLaunch,
    RepositoryLeaseFence, RunBackendHandle, RunClock, RunContext, RunHandle, RunnerExitEvidence,
    RunnerLiveness, RunnerStopProof, RunnerStopReport, longest_run,
};
use crate::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession, GuestTask,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
};
use shared_errors::{WorkerError, WorkerResult};

use super::backend::{
    AntigravityDisks, BackendHandle, BackendSpec, BootTraceKind, DevicePlan, EGRESS_PORT,
    GuestArtifacts, GuestLayerDisk, GuestResources, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES, MAX_VCPUS,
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
const EGRESS_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const EGRESS_EVENT_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_QUEUED_EGRESS_REPLY_FRAMES: usize = 64;
const EGRESS_REQUEST: u8 = 0;
const EGRESS_CREDIT: u8 = 1;
const EGRESS_CANCEL: u8 = 2;
const EGRESS_DUPLEX_DATA: u8 = 3;
const EGRESS_BODY: u8 = 4;
const MAX_EGRESS_PENDING_BODY_BYTES: usize = 2 * MAX_EGRESS_BODY_BYTES;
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
pub(crate) const ANTIGRAVITY_CLI: &str = "antigravity";
const GUEST_CLIS: [(&str, &str, &str); 3] = [
    (CODEX_CLI, CODEX_PROGRAM, CODEX_CLI),
    (CLAUDE_CLI, CLAUDE_PROGRAM, "claude-code"),
    (ANTIGRAVITY_CLI, ANTIGRAVITY_PROGRAM, ANTIGRAVITY_CLI),
];
const CODEX_HOME_KEY: &str = "CODEX_HOME";
const CODEX_REFRESH_TOKEN_URL_KEY: &str = "CODEX_REFRESH_TOKEN_URL_OVERRIDE";
const CODEX_REFRESH_GUEST_ROUTE: &str = "http://127.0.0.1:43175/codex-auth";
const CODEX_CA_CERTIFICATE_KEY: &str = "CODEX_CA_CERTIFICATE";
const CLAUDE_CONFIG_DIR_KEY: &str = "CLAUDE_CONFIG_DIR";
pub(crate) const CODEX_GUEST_PROFILE: &str = "/run/gitvane/codex";
const GUEST_CA_CERTIFICATE: &str = "/run/gitvane/egress-ca.pem";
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
const EGRESS_TUNNEL_LENGTH: u32 = EGRESS_STREAM_LENGTH - 3;
const EGRESS_TUNNEL_STATUS: u16 = 200;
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

mod artifacts;
mod egress;
mod events;
mod handle;
pub(crate) mod helpers;
mod install_egress;
mod mcp;
mod monitor;
mod native;
mod profile;
mod runner;
mod shell;
mod spec;
mod startup;
mod stop;
mod transport;
mod verify;
mod worker;

pub use artifacts::*;
use egress::*;
use events::*;
pub use handle::*;
use helpers::*;
pub use install_egress::InstallGatewayFactory;
pub(crate) use install_egress::{InstallEgress, registry_environment};
pub use mcp::*;
pub use monitor::*;
pub use native::*;
pub use profile::*;
pub use runner::*;
pub use shell::*;
pub use spec::*;
use startup::*;
use stop::*;
pub use transport::*;
use verify::*;
pub use worker::*;
