use crate::agent_author::{
    AuthorArtifact, AuthorArtifactUnavailableReason, AuthorPublishOutcome, author_artifact,
    commit_author_changes, guest_file_tools, parse_author_task, prepare_author_worktree,
    prepare_reviewer_worktree, publish_author_run,
};
use crate::agent_bus::BusService;
use crate::agent_environment::{
    environment_approval_digest, require_setup_approval, runtime_environment_plan,
    stage_agent_environment,
};
use crate::agent_history::AgentHistoryService;
use crate::agent_run_accounts::{cli_for_tool, model_family, run_paid_by_key, tool_for_cli};
use crate::agent_run_launch::RunLaunchConfig;
use crate::dispatch_backoff::DispatchBackoff;
use crate::isolation_backend::{IsolationBackend, MicroVmDetection, MicroVmRedetector};
use crate::jobs::{GitScheduler, MutationInterruption};
use crate::lease_gate::{LeaseMutationAdmission, map_lease_error};
use crate::local_checks::WorktreeDirectoryIdentity;
use crate::repository_scope::{GrantSource, RepositoryScope, repository_identity_from_directory};
use crate::stack_mutation::execute_guarded_stack_mutation;
use crate::tool_permissions::{
    ToolPermission, effective_configuration, host_grant, show_provider_web_allowed,
};
use crate::waiting_tool_calls::WaitingToolCalls;
use agents::guest_mcp::effective_configuration_digest;
use agents::microvm::overlay::ScratchLayer;
use agents::microvm::session::McpHostChannel;
use agents::{
    AccountLeaseGuard, AgentEnvironmentCommand, AgentEnvironmentRun, AgentLaunchRequest,
    AgentResumeRequest, AgentRunFuture, GuestMcpAdmission, LaneDispatcher, LaneLaunch,
    PoolAdmission, PoolPackage, PublicationPermit, RunnerControlFrame, RunnerExitEvidence,
    RunnerLiveness, RunnerOutputFrame, RunnerOutputStream, validate_guest_run_input,
};
use agents::{
    AgentRunner, LeaseError, LeaseService, MAX_LIMIT_ATTEMPTS, RepositoryLeaseControlRecord,
    RepositoryLeaseFence, RepositoryLeasePermit, RepositoryLeaseScope, RepositoryLeaseStatus,
    RunContext, RunHandle, RunLifecycle, RunStartFence, RunTransition, RunnerStopProof,
    RunnerStopReport, RunnerStopVerdict, WorktreeAuthority, apply_run_transition,
};
use engine_git::{
    AgentWorktreeIdentity, CloneCancelHandle, WorktreeBranch, agent_worktree_disk_error,
    agent_worktree_path, current_worktree_branch, current_worktree_path, inspect_agent_worktree,
    inspect_agent_worktree_pinned, list_worktrees, validate_agent_worktree_directory,
};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentHistoryRejection, AgentRunError, AgentRunOutputInvalidCause, AgentRunRequestField,
    AgentStreamRejection, AgentToolingRejection, ConflictAgentRefusal, Error, InvalidRequestSite,
    MicroVmRefusal, MicroVmStage, ModelKeyRefusal, Result,
};
use shared_types::AgentCli;

use shared_types::account_registry::{AccountId, AccountProfile, AccountToolKind};
use shared_types::agent_bus::{
    BusDeliveryId, BusMailbox, BusPage, BusPageRequest, BusPrincipalId, MailboxMode,
};
use shared_types::agent_history::{
    AgentArtifact, AgentArtifactChunk, AgentRunDetail, AgentRunQueueWait,
};
use shared_types::agent_run_metrics::AgentRunMetrics;
use shared_types::agent_runtime::{
    AgentRun, AgentRunEvent, AgentRunId, AgentRunInput, AgentRunOutput, AgentRunOutputTruncation,
    AgentRunPage, AgentRunReplay, AgentRunRequest, AgentWorktreeAvailability, AgentWorktreeOwner,
    AgentWorktreeOwnership, AgentWorktreeOwnershipSnapshot, BoundedText, CliExitDiagnostic,
    CliStderrTail, IsolationClass, MAX_CLI_EXIT_DIAGNOSTIC_BYTES, MAX_CLI_STDERR_TAIL_BYTES,
    RelayExitSignal, RunAttempt, RunFailure, RunGroupId, RunKind, RunState, WorktreeDisposition,
    WorktreeId, validate_agent_run_repository_path,
};
use shared_types::agent_runtime::{MAX_AGENT_RUN_TEXT_BYTES, MAX_PAGE_ROWS, RunTerminal};
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, McpServerActivation, RoleToolTemplate, RunToolGrant,
};
use shared_types::agent_tooling::{
    CliSessionId, LimitSignal, ModelField, ResetTime, TOOL_TEXT_REDACTION,
    ToolTextCredentialPrefix, is_cli_session_key, is_tool_credential_key,
    redact_tool_text_credentials, tool_text_credential_cut,
};
use shared_types::microvm::MicroVmState;
use shared_types::microvm::SessionDescription;
use shared_types::microvm::{EGRESS_HTTPS_PORT, EgressDenyReason, EgressHost, GuestExit};
use shared_types::repository_configuration::{EffectiveConfiguration, ResolutionContext};
use shared_types::text_safety::bounded_line;
use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};
use std::fs::File;
use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use store::account_disk::AccountDisk;
use store::{
    AGENT_RUN_PAGE_LIMIT, AgentArtifactWriteInput, AgentEgressAllowedRecordInput,
    AgentEgressDenialRecordInput, AgentRunRecord, SqlStore, list_server_activations,
    matching_tool_approvals,
};

use tokio::sync::{Mutex as AsyncMutex, Notify, watch};

use crate::repository_leases::{RepositoryLocalLeaseBackend, RepositoryLocalLeasePermit};
use crate::repository_scope::RepositoryAdmission;

mod accounts;
mod artifacts;
mod changes;
mod choice;
mod construction;
mod control;
mod dispatch;
mod egress;
mod inbox;
mod instructions;
mod isolation;
mod kept;
mod live_log;
mod output;
mod overview;
mod queries;
mod reconcile;
mod submit;
mod terminal;
mod vm_terminal;
mod waiting;
use waiting::is_waiting;

pub use agents::microvm::session::{
    VmShell, VmShellEvent, VmShellInput, VmShellOutput, VmShellSize,
};
pub use artifacts::*;
pub use changes::RunOutputRead;
pub(crate) use choice::admit_agent_commit;
pub use choice::{
    confirm_fork_commit, is_commit_confirmed_or_own, is_queued_waiting_for_choice,
    require_fork_confirmation, resolve_repository_choice, set_repository_choice,
    show_repository_choice,
};
pub use egress::*;
use inbox::*;
pub use isolation::IsolationPreflight;
pub use kept::KeptRow;
use live_log::{LiveLog, LiveLogs, LogStream};
pub use live_log::{RunWatch, RunWatchStep, live_log_line, output_tail_start};
pub use output::*;
pub use overview::{AgentRunOverview, AgentRunRepository, repository_folder};
pub use vm_terminal::{PERSON_LEASE_OWNER, TERMINAL_USE_ARTIFACT_KIND, vm_terminal_availability};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRunsUnavailableReason {
    NoRepository,
    RemoteRepository,
}

pub fn repository_unavailable_reason(
    repository: Option<&Path>,
) -> Option<AgentRunsUnavailableReason> {
    match repository {
        None => Some(AgentRunsUnavailableReason::NoRepository),
        Some(path) if path.to_str().is_some_and(shared_types::endpoint::is_remote_endpoint) => {
            Some(AgentRunsUnavailableReason::RemoteRepository)
        }
        Some(_) => None,
    }
}

pub const DEFAULT_RUN_CAPACITY: usize = 4;

pub const AGENT_ARTIFACT_CHUNK_BYTES: u32 = 8 * 1024;

pub const MAX_RETAINED_RUN_OUTPUTS: usize = 16;

const INVALID_EGRESS_HOST: &str = "<invalid>";

const EGRESS_EVENT_TRANSITION_RETRIES: usize = 3;

const FIRST_REVISION: u64 = 0;

const INBOX_START_SEQUENCE: i64 = 0;

const FIRST_ATTEMPT: u64 = 0;

const INBOX_DOORBELL_ATTEMPTS_START: u64 = 0;

const RUN_OWNER_PREFIX: &str = "agent-run-";

const RUN_NAME_SEPARATOR: &str = " \u{b7} ";
const MAX_RUN_NAME_CHARS: usize = 64;

pub fn run_name(lead: &str, detail: &str) -> String {
    bounded_line(&format!("{lead}{RUN_NAME_SEPARATOR}{detail}"), MAX_RUN_NAME_CHARS)
}

pub const RUN_OUTPUT_ARTIFACT_KIND: &str = "run-output";

pub const GUEST_SERIAL_ARTIFACT_KIND: &str = "guest-serial-tail";

pub const CLI_STDERR_ARTIFACT_KIND: &str = "cli-stderr-tail";

pub const RELAY_TRANSPORT_ARTIFACT_KIND: &str = "relay-transport-cause";

pub const GUEST_OUTPUT_CAUSE_ARTIFACT_KIND: &str = "guest-output-cause";

const FINAL_TAIL_ARTIFACT_SUFFIX: &str = "-final";

const RUN_OUTPUT_ARTIFACT_READ_BYTES: u32 = MAX_AGENT_RUN_TEXT_BYTES as u32;

const CLI_USAGE_FIELD: &str = "usage";

const TURN_FAILED_EVENT_MARKER: &str = "\"turn.failed\"";

const TURN_FAILED_EVENT_TYPE: &str = "turn.failed";

const CLI_EVENT_TYPE_FIELD: &str = "type";

const CLI_EVENT_ERROR_MESSAGE_POINTER: &str = "/error/message";

const CLI_EVENT_MESSAGE_FIELD: &str = "message";

const SUCCESS_GUEST_EXIT_CODE: i32 = 0;

const QUEUE_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

const QUEUE_IDLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

const OWNER_LOSS_CONFIRMATION: std::time::Duration = std::time::Duration::from_millis(500);

const TERMINAL_TRANSITION_RETRIES: usize = 3;

pub const MAX_RECOVERY_ERROR_CAUSES_PER_RUN: usize = 16;

const TERMINAL_TRANSITION_BACKOFF: std::time::Duration = std::time::Duration::from_millis(100);

const INBOX_DOORBELL_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

const INBOX_DOORBELL_MAX_RETRY_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(400);

const INBOX_RELAY_ATTACH_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);

const INBOX_RELAY_BIND_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

const INBOX_RELAY_NOT_BOUND_EXIT_CODE: i32 = 1;

const INBOX_SUBSCRIPTION_CLEANUP_ATTEMPTS: usize = 3;

const INBOX_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

const MCP_RELAY_EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

const INBOX_OUTPUT_SETTLEMENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

const INBOX_LEASE_FAST_RETRIES: usize = 3;

const INBOX_WAKE_PROMPT: &str = "Call mcp__gitvane__inbox_list to read pending inbox messages, then handle them according to your existing task instructions.";

pub const AGENT_RUN_REPLAY_CAPACITY: u32 = AGENT_RUN_PAGE_LIMIT;

struct LocalRunStartFence {
    permit: Arc<RepositoryLocalLeasePermit>,
    admission: Arc<RepositoryAdmission>,
    cancel: CloneCancelHandle,
}

impl RunStartFence for LocalRunStartFence {
    fn publish(&self, operation: &mut dyn FnMut() -> Result<()>) -> Result<()> {
        continue_preparing(&self.cancel)?;
        let map = |error| map_lease_conflict(map_lease_error(&self.admission, error));
        let publication = self.permit.enter_publication().map_err(map)?;
        publication.checkpoint().map_err(map)?;
        let result = operation();
        let checked = publication.checkpoint();
        let released = publication.release();
        result?;
        checked.map_err(map)?;
        released.map_err(map)
    }

    fn cancel_handle(&self) -> CloneCancelHandle {
        self.cancel.clone()
    }
}

fn continue_preparing(cancel: &CloneCancelHandle) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(Error::AgentTooling { reason: AgentToolingRejection::Cancelled });
    }
    Ok(())
}

pub trait RunMcpHost: Send + Sync {
    fn register<'a>(
        &'a self,
        grant: RunToolGrant,
        role: AgentRole,
        repository_identity: String,
        effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

    fn serve<'a>(
        &'a self,
        channel: McpHostChannel,
        grant: RunToolGrant,
        effective: EffectiveConfiguration,
        relay_exited: Arc<RelayExitSignal>,
        waiting: Arc<WaitingToolCalls>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

pub fn validate_active_server_definitions(
    effective: &EffectiveConfiguration,
    activations: &[McpServerActivation],
    repository_path: &Path,
) -> Result<()> {
    for activation in activations.iter().filter(|activation| activation.active()) {
        let definition =
            effective.mcp_servers.iter().find(|server| server.id == activation.server_id()).ok_or(
                Error::AgentTooling { reason: AgentToolingRejection::ServerActivationRejected },
            )?;
        let digest = definition.definition_digest(repository_path).map_err(|_| {
            Error::AgentTooling { reason: AgentToolingRejection::ServerActivationRejected }
        })?;
        if digest != activation.definition_digest() {
            return Err(Error::AgentTooling {
                reason: AgentToolingRejection::ServerActivationRejected,
            });
        }
    }
    Ok(())
}

struct LiveRun {
    handle: Arc<RunHandle>,
    runner: Arc<dyn AgentRunner>,
    lifecycle: Arc<RunLifecycle>,
    output_slot: Arc<OutputSlot>,
    permit: Arc<RepositoryLocalLeasePermit>,
    repository_id: String,
    kind: RunKind,
    repository_path: String,
    account_lease: Option<AccountLeaseGuard>,
    account_package: Option<PoolPackage>,
    subscription_cli: bool,
    account_disk: Option<Arc<AccountDisk>>,
}

struct OutputSlot {
    opened_at: std::time::Instant,
    value: AsyncMutex<Option<Result<AgentRunOutput>>>,
    failure_output: AsyncMutex<Option<Vec<u8>>>,
    output_cause: AsyncMutex<Option<Vec<u8>>>,
    session: AsyncMutex<Option<Result<Option<CliSessionId>>>>,
    artifact_root: Option<PathBuf>,
    artifact_kind: String,
    artifact_id: AsyncMutex<Option<String>>,
    artifact_capacity: AtomicBool,
    serial_artifact_kind: String,
    stderr_artifact_kind: String,
    transport_artifact_kind: String,
    output_cause_artifact_kind: String,
    transport_cause: Arc<AsyncMutex<Option<Vec<u8>>>>,
    stderr_tail: Arc<AsyncMutex<Vec<u8>>>,
    limit_signals: AsyncMutex<Option<(Option<LimitSignal>, Option<LimitSignal>)>>,
    account_refusal: AsyncMutex<Option<ModelKeyRefusal>>,
    sign_in_ended: AtomicBool,
    notify: Notify,
    consumed: AtomicBool,
    finished: AtomicBool,
    pending_inbox_failure_stop: AtomicBool,
    stop_output: AtomicBool,
    stop_output_notify: Notify,
}

struct RunGrant {
    permit: Arc<RepositoryLocalLeasePermit>,
    admission: Arc<RepositoryAdmission>,
    repository_path: String,
    owner: String,
    cancel: CloneCancelHandle,
}

enum RunClaim {
    Granted(RunGrant),
    Settled(Box<AgentRun>),
}

struct RunWorktreeAuthority {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    identity: AgentWorktreeIdentity,
    common_directory: File,
    checkout_directory: Arc<File>,
}

struct UnavailableRunner;

impl AgentRunner for UnavailableRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, _context: RunContext) -> AgentRunFuture<RunHandle> {
        Box::pin(async { Err(isolation_unavailable()) })
    }

    fn inspect(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        Box::pin(async { Err(isolation_unavailable()) })
    }

    fn stop(&self, _handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        Box::pin(async { Err(isolation_unavailable()) })
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

impl WorktreeAuthority for RunWorktreeAuthority {
    fn canonical_path(&self) -> &Path {
        &self.identity.canonical_path
    }

    fn common_repository_path(&self) -> &Path {
        self.admission.common()
    }

    fn validate(&self) -> std::result::Result<(), LeaseError> {
        self.scope
            .validate_repository_admission(&self.admission)
            .map_err(|_| LeaseError::AuthorityRefused)
    }

    fn validate_directory(&self, directory: &File) -> std::result::Result<(), LeaseError> {
        validate_agent_worktree_directory(
            &self.common_directory,
            directory,
            self.admission.common(),
            &self.identity,
        )
        .map_err(|_| LeaseError::AuthorityRefused)
    }

    fn inspected_directory(&self) -> Option<&File> {
        Some(self.checkout_directory.as_ref())
    }
}

pub struct GuestMcpRun {
    pub run_id: AgentRunId,
    pub run_kind: RunKind,
}

#[derive(Clone)]
struct PendingRecoveryProof {
    runner: Arc<dyn AgentRunner>,
    proof: RunnerStopProof,
}

async fn record_recovery_error_cause_once(
    logged: &AsyncMutex<HashMap<AgentRunId, HashSet<String>>>,
    run_id: AgentRunId,
    error: &Error,
) -> bool {
    let mut logged = logged.lock().await;
    let causes = logged.entry(run_id).or_insert_with(HashSet::new);
    if causes.len() >= MAX_RECOVERY_ERROR_CAUSES_PER_RUN {
        return false;
    }
    causes.insert(error.to_string())
}

#[derive(Clone)]
pub struct RunServices {
    scope: Arc<RepositoryScope>,
    reconciliation_repository: Option<String>,
    pub(crate) store: Arc<SqlStore>,
    scheduler: GitScheduler,
    leases: Arc<LeaseService>,
    capacity: usize,
    account_pool: Option<Arc<agents::AccountPool>>,
    lane_dispatcher: Option<Arc<LaneDispatcher>>,
    lane_profile_root: Option<PathBuf>,
    durable_account_pool: bool,
    require_account_pool: bool,
    admission: Arc<Mutex<()>>,
    reconciled: Arc<AtomicBool>,
    reconcile_lock: Arc<AsyncMutex<()>>,
    dispatch_lock: Arc<AsyncMutex<()>>,
    queue_worker_started: Arc<AtomicBool>,
    queue_notify: Arc<Notify>,
    settlement_notify: Arc<Notify>,
    queue_lifetime: Arc<()>,
    command_run_ids: Option<Arc<Mutex<HashSet<AgentRunId>>>>,
    started_at_ms: i64,
    waiting: Arc<Mutex<waiting::WaitingRuns>>,
    launch: Arc<Mutex<RunLaunchConfig>>,
    reload_launch_from_store: bool,
    backend: Arc<watch::Sender<IsolationBackend>>,
    micro_vm_redetector: Option<Arc<MicroVmRedetector>>,
    redetect_lock: Arc<Mutex<()>>,
    mcp_host: Option<Arc<dyn RunMcpHost>>,
    waiting_tool_calls: Arc<WaitingToolCalls>,
    bus: Option<BusService>,
    live: Arc<AsyncMutex<HashMap<AgentRunId, LiveRun>>>,
    abandoned_authors: Arc<AsyncMutex<HashSet<AgentRunId>>>,
    terminal_recovery: Arc<AsyncMutex<HashMap<AgentRunId, RunFailure>>>,
    terminal_recovery_errors: Arc<AsyncMutex<HashSet<AgentRunId>>>,
    microvm_recovery_errors: Arc<AsyncMutex<HashMap<AgentRunId, HashSet<String>>>>,
    recovery_completion_errors: Arc<AsyncMutex<HashMap<AgentRunId, HashSet<String>>>>,
    pending_terminal_settlements: Arc<AsyncMutex<HashSet<AgentRunId>>>,
    pending_recovery_proofs: Arc<AsyncMutex<HashMap<AgentRunId, PendingRecoveryProof>>>,
    outputs: Arc<AsyncMutex<HashMap<AgentRunId, Arc<OutputSlot>>>>,
    retained_outputs: Arc<AsyncMutex<HashMap<AgentRunId, VecDeque<Arc<OutputSlot>>>>>,
    live_logs: Arc<LiveLogs>,
    idle_wakes: Arc<AsyncMutex<HashSet<AgentRunId>>>,
    model_list_repeats: Arc<AsyncMutex<HashMap<AgentRunId, u64>>>,
    dispatch_backoff: Arc<AsyncMutex<DispatchBackoff>>,
    finishing: Arc<AtomicBool>,
    history_root: Option<PathBuf>,
    granted_only: bool,
    paused_proofs: Arc<AsyncMutex<HashMap<AgentRunId, RunnerStopReport>>>,
    key_lease_opener: Option<agents::HostKeyLeaseOpener>,
    program_fetching: Arc<AtomicBool>,
    program_waiters: Arc<Mutex<HashSet<AgentRunId>>>,
    taken_over: Arc<Mutex<HashMap<AgentRunId, RepositoryLocalLeasePermit>>>,
    preparing: Arc<Mutex<HashMap<AgentRunId, CloneCancelHandle>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReconcileScope {
    All,
    Blocked,
    Run(AgentRunId),
}

#[derive(Clone, Copy)]
enum Control {
    Cancel,
    Pause,
    Finish,
}

async fn cleanup_live(
    lifecycle: &RunLifecycle,
    entry: &LiveRun,
    settled: &AgentRunRecord,
) -> Result<AgentRunRecord> {
    let run_id = settled.run.run_id;
    let stop = lifecycle
        .stop(run_id, settled.run.revision, entry.permit.as_ref(), entry.handle.as_ref())
        .await?;
    lifecycle
        .cleanup(
            run_id,
            settled.run.revision,
            RepositoryLeaseScope { repository_path: &entry.repository_path, permit: &entry.permit },
            stop,
            now_ms()?.max(settled.run.updated_at_ms),
        )
        .await
}

async fn retire_limit_error(
    services: &RunServices,
    entries: &mut HashMap<AgentRunId, LiveRun>,
    current: &AgentRunRecord,
    failure: RunFailure,
) -> Result<()> {
    let run_id = current.run.run_id;
    let live = entries
        .get(&run_id)
        .ok_or_else(|| run_error(AgentRunError::NotFound { run_id: run_id.to_hex() }))?;
    services.stop_terminal_guest(current, live).await?;
    services.terminal_failure_transition(current, live, failure).await?;
    let mut entry = entries
        .remove(&run_id)
        .ok_or_else(|| run_error(AgentRunError::NotFound { run_id: run_id.to_hex() }))?;
    let released =
        if let Some(mut lease) = entry.account_lease.take() { lease.release() } else { Ok(()) };
    drop(entry);
    services.outputs.lock().await.remove(&run_id);

    services.queue_notify.notify_one();
    released
}

async fn retire_admission_failure(
    services: &RunServices,
    entries: &mut HashMap<AgentRunId, LiveRun>,
    current: &AgentRunRecord,
    recovery_failure: RunFailure,
) {
    if let Err(error) = retire_limit_error(services, entries, current, RunFailure::Admission).await
    {
        eprintln!("agent run limit retirement failed: {error}");
        services.hand_off_terminal_recovery(current.run.run_id, recovery_failure).await;
    }
}

fn apply_control(
    runtime: &tokio::runtime::Handle,
    store: &SqlStore,
    run_id: AgentRunId,
    revision: u64,
    action: Control,
) -> Result<AgentRun> {
    let current = runtime.block_on(store.get_agent_run(run_id))?;
    if current.run.revision != revision {
        return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
    }
    if matches!(
        (action, current.run.state),
        (Control::Cancel, RunState::Cancelling) | (Control::Pause, RunState::Pausing)
    ) {
        return transition_record(
            runtime,
            store,
            &current,
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
        );
    }
    let requested = match action {
        Control::Cancel => RunTransition::CancelRequested,
        Control::Pause => RunTransition::PauseRequested,
        Control::Finish => {
            return transition_record(runtime, store, &current, RunTransition::Completed);
        }
    };
    let intent = transition_record(runtime, store, &current, requested)?;
    let intent_record = runtime.block_on(store.get_agent_run(run_id))?;
    if intent_record.run.revision != intent.revision {
        return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
    }
    let final_transition = match action {
        Control::Cancel
            if matches!(
                current.run.state,
                RunState::Idle | RunState::Paused | RunState::WaitingForAccount
            ) =>
        {
            RunTransition::Cancelled
        }
        Control::Cancel | Control::Pause | Control::Finish => {
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed)
        }
    };
    transition_record(runtime, store, &intent_record, final_transition)
}

fn transition_record(
    runtime: &tokio::runtime::Handle,
    store: &SqlStore,
    record: &AgentRunRecord,
    transition: RunTransition,
) -> Result<AgentRun> {
    let now = now_ms()?.max(record.run.updated_at_ms);
    let (next, step) = apply_run_transition(record, &transition, now)?;
    runtime.block_on(store.transition_agent_run(record.run.run_id, record.run.revision, next, step))
}

async fn transition_record_async(
    store: &SqlStore,
    record: &AgentRunRecord,
    transition: RunTransition,
) -> Result<AgentRun> {
    transition_record_at(store, record, transition, now_ms()?).await
}

async fn transition_record_at(
    store: &SqlStore,
    record: &AgentRunRecord,
    transition: RunTransition,
    at_ms: i64,
) -> Result<AgentRun> {
    let at_ms = at_ms.max(record.run.updated_at_ms);
    let (next, step) = apply_run_transition(record, &transition, at_ms)?;
    store.transition_agent_run(record.run.run_id, record.run.revision, next, step).await
}

async fn active_run_counts(
    store: &SqlStore,
    candidate: &AgentRun,
    in_flight_admissions: &HashSet<AgentRunId>,
) -> Result<(usize, Option<AgentRunId>)> {
    let mut cursor = None;
    let mut total = in_flight_admissions.len();
    let mut repository = None;
    let unsettled_microvm_runs = store
        .list_unsettled_microvms()
        .await?
        .into_iter()
        .map(|record| record.session.run_id)
        .collect::<HashSet<_>>();
    loop {
        let page = store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
        for record in page.rows {
            if (matches!(
                record.run.state,
                RunState::Preparing | RunState::Running | RunState::Pausing | RunState::Cancelling
            ) || record.run.state == RunState::RecoveryBlocked
                && unsettled_microvm_runs.contains(&record.run.run_id))
                && record.owner_instance_id.is_some()
            {
                if !in_flight_admissions.contains(&record.run.run_id) {
                    total = total.checked_add(1).ok_or_else(persistence)?;
                }
                if repository.is_none()
                    && record.run.repository_id == candidate.repository_id
                    && !(candidate.kind == RunKind::Author
                        && record.run.kind == RunKind::Author
                        && matches!(record.run.state, RunState::Preparing | RunState::Running))
                {
                    repository = Some(record.run.run_id);
                }
            }
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok((total, repository)),
        }
    }
}

fn existing_run(
    runtime: &tokio::runtime::Handle,
    store: &SqlStore,
    request: &AgentRunRequest,
    repository_id: &str,
) -> Result<Option<AgentRun>> {
    match runtime.block_on(store.get_agent_run(request.run_id)) {
        Ok(record) => {
            if record.run.repository_id != repository_id {
                return Err(Error::invalid_agent_run(InvalidRequestSite::RunRequestMismatch));
            }
            if record.task_ref != request.task_ref {
                return Err(run_error(AgentRunError::InvalidRequestField {
                    field: AgentRunRequestField::TaskRef,
                }));
            }
            if record.run.kind != request.kind
                || record.run.display_name != request.display_name
                || record.run.provider != request.provider
                || record.run.ticket_ref != request.ticket_ref
                || record.input.as_ref() != Some(&request.input)
                || record.run.required_isolation != request.required_isolation
                || record.source_worktree_path.as_deref() != Some(request.repository_path.as_str())
            {
                return Err(Error::invalid_agent_run(InvalidRequestSite::RunRequestMismatch));
            }
            Ok(Some(record.run))
        }
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn classify_run_replay(sequence: u64, events: Vec<AgentRunEvent>) -> AgentRunReplay {
    let mut next_sequence = sequence;
    let mut gap_after_sequence = None;
    for event in &events {
        if event.sequence != next_sequence.saturating_add(1) && gap_after_sequence.is_none() {
            gap_after_sequence = Some(next_sequence);
        }
        next_sequence = event.sequence;
    }
    AgentRunReplay { events, next_sequence, gap_after_sequence }
}

fn repository_id(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))
}

pub(crate) fn path_available(path: &Path) -> Result<bool> {
    let text =
        path.to_str().ok_or_else(|| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
    match engine_git::repository_metadata(text) {
        Ok(_) => Ok(true),
        Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => Ok(false),
        Err(error) => Err(error),
    }
}

fn now_ms() -> Result<i64> {
    crate::unix_millis::now().map_err(|_| persistence())
}

fn launch_request(record: &AgentRunRecord) -> Result<(ModelField, AgentLaunchRequest)> {
    let input = record.input.clone().ok_or_else(|| {
        run_error(AgentRunError::InputUnavailable { run_id: record.run.run_id.to_hex() })
    })?;
    let model =
        input.provider_model().cloned().ok_or_else(|| run_error(AgentRunError::ModelRequired))?;
    let request = AgentLaunchRequest::new(input, vec![model.clone()], Vec::new())?;
    Ok((model, request))
}

fn without_model(input: &AgentRunInput, pin: Option<&AccountId>) -> Result<AgentRunInput> {
    let mut rebuilt =
        AgentRunInput::new(input.instructions().clone(), input.context_refs().to_vec())?;
    if let Some(bundle) = input.conflict_bundle() {
        rebuilt = rebuilt.with_conflict_bundle(bundle.clone());
    }
    if let Some(pin) = pin {
        rebuilt = rebuilt.with_account_pin(pin.clone());
    }
    Ok(rebuilt)
}

fn run_error(reason: AgentRunError) -> Error {
    Error::AgentRun { reason }
}

fn launch_error_transition(error: &Error) -> RunTransition {
    match error.root_cause() {
        Error::MicroVmHostRejected { cause } => {
            RunTransition::Failed(RunFailure::RunnerHostRejected { cause: cause.clone() })
        }
        Error::MicroVmRefused {
            stage,
            reason: MicroVmRefusal::GuestProtocolVersionSkew { .. },
        } => RunTransition::Failed(RunFailure::RunnerHostRejected {
            cause: Box::new(shared_errors::HostFailureCause::from_error(error, *stage)),
        }),
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } } => {
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid } => {
            RunTransition::Failed(RunFailure::EnvironmentConfigurationInvalid)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationVersion } => {
            RunTransition::Failed(RunFailure::EnvironmentConfigurationVersion)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable } => {
            RunTransition::Failed(RunFailure::EnvironmentRepositoryUnavailable)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported } => {
            RunTransition::Failed(RunFailure::EnvironmentSetupUnsupported)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupFailed } => {
            RunTransition::Failed(RunFailure::EnvironmentSetupFailed)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentSetupTimedOut } => {
            RunTransition::Failed(RunFailure::EnvironmentSetupTimedOut)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable } => {
            RunTransition::Failed(RunFailure::EnvironmentNetworkUnavailable)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable } => {
            RunTransition::Failed(RunFailure::EnvironmentLayerUnavailable)
        }
        Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable } => {
            RunTransition::Failed(RunFailure::EnvironmentRestoreUnavailable)
        }
        Error::AgentRun {
            reason:
                AgentRunError::EnvironmentOverlayUnavailable
                | AgentRunError::GuestRuntimeSetupFailed { .. },
        } => RunTransition::Failed(RunFailure::EnvironmentOverlayUnavailable),
        Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } } => {
            RunTransition::Failed(RunFailure::WorktreeChanged)
        }
        Error::AgentRun { reason: AgentRunError::ModelRequired } => {
            RunTransition::Failed(RunFailure::ModelRequired)
        }
        kept @ (Error::StoreHeldByOtherVersion { .. }
        | Error::Store { operation: "lease", .. }
        | Error::WorkingFile { .. }) => {
            RunTransition::Failed(RunFailure::Validation { reason: kept.to_string() })
        }
        Error::WorktreeRollbackFailed { original, .. }
            if matches!(**original, Error::WorkingFile { .. }) =>
        {
            RunTransition::Failed(RunFailure::Validation { reason: error.to_string() })
        }
        Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed } => {
            RunTransition::Failed(RunFailure::SubscriptionRefreshFailed)
        }
        Error::ModelKeyRefused { reason } => {
            RunTransition::Failed(RunFailure::ModelAccountRefused { refusal: *reason })
        }
        Error::AgentRun { reason: AgentRunError::Persistence } => {
            RunTransition::Failed(RunFailure::Persistence)
        }
        Error::AgentRun { reason: AgentRunError::InvalidRequest { site } } => {
            RunTransition::Failed(RunFailure::InvalidRequestAt(*site))
        }
        Error::AgentRun { reason: AgentRunError::InvalidRequestField { field } } => {
            let site = match field {
                AgentRunRequestField::TaskRef => InvalidRequestSite::TaskRefInvalid,
                AgentRunRequestField::LocalTaskRef => InvalidRequestSite::LocalTaskRefInvalid,
            };
            RunTransition::Failed(RunFailure::InvalidRequestAt(site))
        }
        Error::Validation { reason } => {
            RunTransition::Failed(RunFailure::Validation { reason: reason.clone() })
        }
        Error::RevisionInvalid { .. } => RunTransition::Failed(RunFailure::Validation {
            reason: shared_errors::REVISION_INVALID_REASON.to_owned(),
        }),
        Error::AgentTooling { reason } => RunTransition::Failed(tooling_run_failure(*reason)),
        Error::ConflictAgentRefused {
            reason:
                ConflictAgentRefusal::StagedBundleMismatch {
                    path,
                    expected_sha256,
                    actual_sha256,
                    expected_bytes,
                    actual_bytes,
                },
        } => RunTransition::Failed(RunFailure::StagedBundleMismatch {
            path: path.clone(),
            expected_sha256: expected_sha256.clone(),
            actual_sha256: actual_sha256.clone(),
            expected_bytes: *expected_bytes,
            actual_bytes: *actual_bytes,
        }),
        Error::MicroVmRefused { reason: MicroVmRefusal::UserLayerBaseIncompatible, .. } => {
            RunTransition::Failed(RunFailure::UserLayerBaseIncompatible)
        }
        Error::AgentRun {
            reason:
                AgentRunError::IsolationUnavailable { .. }
                | AgentRunError::ChoiceRequired { .. }
                | AgentRunError::RunsNotAllowed { .. },
        } => RunTransition::Failed(RunFailure::IsolationUnavailable),
        Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { .. } } => {
            RunTransition::Failed(RunFailure::ForkConfirmationRequired)
        }
        Error::AgentRun { reason: AgentRunError::VmSignInRequired { .. } } => {
            RunTransition::Failed(RunFailure::SubscriptionRefreshFailed)
        }
        Error::AgentRun {
            reason:
                AgentRunError::AntigravityTermsUnconfirmed
                | AgentRunError::EnvironmentApprovalRequired { .. },
        }
        | Error::MicroVmRefused {
            reason:
                MicroVmRefusal::ProgramMissing { .. } | MicroVmRefusal::ProgramDownloadFailed { .. },
            ..
        } => RunTransition::Failed(RunFailure::Validation { reason: error.to_string() }),
        _ => RunTransition::Failed(RunFailure::RunnerLost),
    }
}

fn inspection_refusal(run_id: AgentRunId, error: Error) -> Error {
    match error {
        disk @ Error::WorkingFile { .. } => disk,
        _ => run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }),
    }
}

fn refusal_failure(refusal: &Error) -> RunFailure {
    match refusal {
        Error::WorkingFile { .. } => RunFailure::Validation { reason: refusal.to_string() },
        _ => RunFailure::WorktreeChanged,
    }
}

pub(crate) fn recorded_worktree_identity(record: &AgentRunRecord) -> Result<AgentWorktreeIdentity> {
    Ok(AgentWorktreeIdentity {
        repository_id: record.run.repository_id.clone(),
        worktree_id: record.run.worktree_id.ok_or_else(persistence)?,
        canonical_path: PathBuf::from(record.run.worktree_path.as_deref().ok_or_else(persistence)?),
        admin_identity: record.worktree_admin_identity.clone().ok_or_else(persistence)?,
    })
}

fn is_inbox_recoverable_failure(failure: &RunFailure) -> bool {
    matches!(
        failure,
        RunFailure::InboxDeliveryFailed
            | RunFailure::InboxRelayUnavailable
            | RunFailure::InboxRelayExited { .. }
            | RunFailure::AgentCliExited { .. }
            | RunFailure::RunnerLost
            | RunFailure::RunnerStageFailed { .. }
            | RunFailure::RunnerHostRejected { .. }
            | RunFailure::RunnerExitCode { .. }
            | RunFailure::RunnerFailed
            | RunFailure::EgressSocketStalled
            | RunFailure::OutputInvalid { .. }
            | RunFailure::InboxProtocolRejected
            | RunFailure::ToolProtocolRejected
            | RunFailure::ToolResultRejected
            | RunFailure::ToolStaleGrant
            | RunFailure::ToolTimedOut
            | RunFailure::ToolLimitExceeded
    )
}

fn tooling_run_failure(reason: AgentToolingRejection) -> RunFailure {
    match reason {
        AgentToolingRejection::Denied
        | AgentToolingRejection::RetrievalWithDocumentEdge
        | AgentToolingRejection::CallNotWaiting => RunFailure::ToolDenied,
        AgentToolingRejection::StaleGrant => RunFailure::ToolStaleGrant,
        AgentToolingRejection::TimedOut => RunFailure::ToolTimedOut,
        AgentToolingRejection::Cancelled => RunFailure::ToolCancelled,
        AgentToolingRejection::RejectedResult => RunFailure::ToolResultRejected,
        AgentToolingRejection::PathRejected => RunFailure::ToolPathRejected,
        AgentToolingRejection::OidRejected | AgentToolingRejection::RangeRejected => {
            RunFailure::ToolProtocolRejected
        }
        AgentToolingRejection::ModelRejected => RunFailure::ModelRejected,
        AgentToolingRejection::ModelUnavailable => RunFailure::ModelUnavailable,
        AgentToolingRejection::LimitExceeded => RunFailure::ToolLimitExceeded,
        AgentToolingRejection::ProtocolRejected => RunFailure::ToolProtocolRejected,
        AgentToolingRejection::StreamRejected { .. } => RunFailure::ToolStreamRejected,
        AgentToolingRejection::ServerActivationRejected => RunFailure::ToolServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected => RunFailure::ToolServerLaunchRejected,
        AgentToolingRejection::HostProfileRequired
        | AgentToolingRejection::HostKeyCredentialInvalid
        | AgentToolingRejection::HostKeyProgramUnsupported
        | AgentToolingRejection::HostKeyConfigurationRejected => {
            RunFailure::EnvironmentConfigurationInvalid
        }
        AgentToolingRejection::KeyAccountAnswerRequired => RunFailure::KeyAccountAnswerRequired,
    }
}

fn isolation_unavailable() -> Error {
    run_error(AgentRunError::IsolationUnavailable {
        required: IsolationClass::MicroVm.to_string(),
        micro_vm_refusal: None,
    })
}

fn invalid_transition(from: RunState, to: RunState) -> Error {
    run_error(AgentRunError::InvalidTransition {
        from: run_state_name(from).to_owned(),
        to: run_state_name(to).to_owned(),
    })
}

pub fn run_state_name(state: RunState) -> &'static str {
    match state {
        RunState::Queued => "queued",
        RunState::WaitingForAccount => "waiting for an account",
        RunState::Preparing => "preparing",
        RunState::Running => "running",
        RunState::Idle => "idle",
        RunState::Pausing => "pausing",
        RunState::Paused => "paused",
        RunState::Cancelling => "cancelling",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::RecoveryBlocked => "recovery blocked",
    }
}

fn persistence() -> Error {
    run_error(AgentRunError::Persistence)
}

fn map_lease_conflict(error: Error) -> Error {
    match error {
        Error::WorktreeOccupiedByAgent { owner, task_id, .. } => {
            run_error(AgentRunError::LeaseOccupied { owner, task_id })
        }
        other => other,
    }
}
