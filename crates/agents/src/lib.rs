mod directory_walk;
mod lease_validation;
mod leases;
pub use leases::{
    DirectoryIdentity, LeaseClock, LeaseError, LeaseId, LeaseResult, LeaseService, LeaseSnapshot,
    LeaseStatus, MutationPermit, OwnerSession, RepositoryMutationPermit, RepositoryReservation,
    SystemLeaseClock, WorkerLease, WorktreeAuthority, WorktreeHandle,
};

mod lease_control;
pub use lease_control::{
    CONTROL_RECORD_VERSION, MAX_CONTROL_RECORD_BYTES, PublicationPermit, RepositoryLeaseAcquire,
    RepositoryLeaseBackend, RepositoryLeaseChecksum, RepositoryLeaseControlRecord,
    RepositoryLeaseFence, RepositoryLeaseGrant, RepositoryLeaseHolder, RepositoryLeasePermit,
    RepositoryLeaseStatus,
};

mod worker;
pub use worker::{
    OwnedWorker, WorkerContext, WorkerStartChecks, WorkerTiming, cancellation_refusal,
    start_owned_worker,
};
mod child_io;
mod claude_account;
mod host_process;
pub use child_io::{
    CapturedOutput, ChildCapture, ChildCaptureError, ChildCaptureOptions, ChildIoWait,
    PROCESS_CONTROL_INTERVAL, capture_child,
};
mod process;
pub use host_process::{
    HostProcess, ProcessGroupGuard, cli_launch_paths, cli_search_paths, cli_search_paths_in,
    cli_search_paths_without_shell, executable_file, start_bounded_host_process,
};
mod cli_session_files;
mod run_value_redaction;
pub use cli_session_files::place_cli_session;
mod host_launch;
mod host_mcp;
pub use host_launch::{
    HostCliLocations, HostKeyLease, HostKeyLeaseOpener, HostKeyRunCredential, PreparedLaneLaunch,
    host_cli_environment, host_cli_locations_for, host_executable, locate_host_cli,
};
pub use host_mcp::{HostMcpEndpoint, HostMcpServer, add_host_mcp_servers, host_server_environment};
mod host_bundle_reader;
mod host_relay;
pub use host_relay::{HostRelayListener, run_host_relay_helper};
mod host_runner;
pub use host_runner::{
    HostContainedWorkerBackend, HostIdentityLookup, HostIdentityRecorder, HostRunner,
    PersistedHostProcessIdentity,
};
pub use process::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerCompletion,
    ContainedWorkerSession, GuestTask, MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROCESS_RUNTIME,
    MAX_WORKER_PROCESS_STOP_WINDOW, MAX_WORKER_PROFILE_ARGUMENTS, MAX_WORKER_PROFILE_ENVIRONMENT,
    MAX_WORKER_PROFILE_VALUE_BYTES, MIN_WORKER_OUTPUT_UPDATES, OwnedContainedWorker,
    PROCESS_IDENTITY_JSON_MAX_BYTES, WORKER_PROCESS_OUTPUT_OPERATION,
    WORKER_PROCESS_WAIT_OPERATION, WorkerAdmission, WorkerOutputReceiver, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, current_process_identity_json,
    process_identity_live_json, start_owned_contained_worker,
    start_owned_contained_worker_with_start_check,
};
mod codex_account;
mod vendor_auth_probe;
mod vendor_program;

pub use claude_account::{
    claude_account_environment, claude_config_environment, claude_sign_in, claude_sign_out,
};
pub use codex_account::{codex_account_environment, codex_sign_in};
pub use model_lanes::{checked_profile_directory, ensure_key_profile_directory};
pub use vendor_auth_probe::{
    LoginStamp, SignInFileState, VendorSignIn, codex_login_stamp, sign_in_file_state,
};

mod advisory;
mod cli_driver;
mod codex_reset;
pub use codex_reset::cli_clock;
pub mod conflict_delivery;
pub use cli_driver::{
    ACCOUNT_DEFAULT_MODEL, ANTIGRAVITY_CLI_VERSION, AgentCliDriver, AgentCliStream,
    AgentLaunchRequest, AgentResumeRequest, AntigravityDriver, CLAUDE_CODE_CLI_VERSION,
    CLAUDE_CONFIG_DIR_KEY, CODEX_CLI_VERSION, CODEX_HOME_KEY, ClaudeCodeDriver, CliFileTools,
    CliRecordRetention, CliRecordSequence, CodexDriver, GuestCommandSpec, GuestStdinMode,
    MAX_AVAILABLE_MODELS, MAX_CLI_STREAM_BYTES, MAX_CLI_STREAM_EVENT_BYTES, MAX_CLI_STREAM_RECORDS,
    MAX_GUEST_ENVIRONMENT_ENTRIES, MAX_GUEST_ENVIRONMENT_VALUE_BYTES, ReadableKind, ReadableLine,
    RelayTarget, account_refusal_from_cli_output, account_refusal_from_status, agent_messages,
    antigravity_reply, cli_driver_for, cli_record_retention, cli_record_tool_name,
    codex_model_list_unread, completed_session_from_cli_output, final_agent_reply, is_cli_notice,
    limit_signal_from_cli_output, limited_session_from_cli_output, readable_output,
    reported_usage_from_cli_output, sign_in_ended_in_cli_output,
    terminal_limit_signal_from_cli_output, unknown_cli_event_cause, validate_guest_run_input,
};
mod account_pool;
pub mod guest_mcp;
pub mod microvm;
mod model_lanes;
mod run_clock;
mod run_lifecycle;
mod session_event_sequence;
pub use account_pool::{
    AccountLease, AccountLeaseGuard, AccountPool, AccountPoolClock, AccountPreference,
    CoolingUntil, MAX_POOL_BACKOFF_MS, MIN_POOL_BACKOFF_MS, ModelAccount, PoolAccountStatus,
    PoolAdmission, PoolPackage, SystemAccountPoolClock,
};
pub use model_lanes::{
    ApiKeyLane, LaneDispatch, LaneDispatcher, LaneHealth, LaneLaunch, LaneProvenance,
    ModelLaneAdapter, SubscriptionLane,
};
pub use run_clock::{CallUserWait, MAX_RUN_USER_WAIT, RunCall, RunClock, UserWait, longest_run};
pub use run_lifecycle::{
    AgentEnvironmentCommand, AgentEnvironmentRun, AgentRunFuture, AgentRunner, GuestLaunchProfile,
    GuestMcpAdmission, GuestRunLaunch, MAX_LIMIT_ATTEMPTS, PreparedEnvironmentKey,
    RETAINED_AUTHOR_WORKTREE_LIMIT, ReconcileObservation, ReconcileReport, RepositoryLeaseScope,
    RepositoryNetworkPolicy, RunBackendHandle, RunContext, RunHandle, RunLifecycle, RunStartFence,
    RunTransition, RunnerControlFrame, RunnerExitEvidence, RunnerLiveness, RunnerOutputFrame,
    RunnerOutputStream, RunnerStopProof, RunnerStopReport, RunnerStopVerdict, apply_run_transition,
};

fn rejected(reason: shared_errors::AgentToolingRejection) -> shared_errors::Error {
    shared_errors::Error::AgentTooling { reason }
}
