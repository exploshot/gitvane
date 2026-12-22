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
mod host_process;
pub use child_io::{
    CapturedOutput, ChildCapture, ChildCaptureError, ChildCaptureOptions, ChildIoWait,
    PROCESS_CONTROL_INTERVAL, capture_child,
};
pub mod os_sandbox;
mod process;
pub use host_process::{
    HostProcess, ProcessGroupGuard, start_bounded_host_process, start_bounded_host_process_stdout,
};
#[cfg(feature = "test-support")]
pub use process::process_identity_json_for_test;
#[cfg(feature = "test-support")]
pub use process::start_owned_process_with_recorder_for_test;
pub use process::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerCompletion,
    ContainedWorkerSession, GuestTask, MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROCESS_RUNTIME,
    MAX_WORKER_PROCESS_STOP_WINDOW, MAX_WORKER_PROFILE_ARGUMENTS, MAX_WORKER_PROFILE_ENVIRONMENT,
    MAX_WORKER_PROFILE_VALUE_BYTES, MIN_WORKER_OUTPUT_UPDATES, OwnedContainedWorker, OwnedProcess,
    PROCESS_IDENTITY_JSON_MAX_BYTES, RawOutputReceiver, RawOutputUpdate,
    WORKER_PROCESS_DIRECTORY_OPERATION, WORKER_PROCESS_DRAIN_OPERATION,
    WORKER_PROCESS_INPUT_OPERATION, WORKER_PROCESS_OUTPUT_OPERATION,
    WORKER_PROCESS_RUNTIME_OPERATION, WORKER_PROCESS_SIGNAL_OPERATION,
    WORKER_PROCESS_WAIT_OPERATION, WorkerAdmission, WorkerOutputReceiver, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile, current_process_identity_json,
    process_identity_live_json, start_owned_contained_worker,
    start_owned_contained_worker_with_start_check, start_owned_process,
    start_owned_process_with_start_check,
};
mod vendor_auth_probe;
pub use model_lanes::checked_profile_directory;
pub use vendor_auth_probe::{
    CodexLoginStamp, CredentialPublication, VendorSignIn, codex_login_stamp,
    read_selected_cli_credential, replace_selected_cli_credential_if_unchanged, vendor_sign_in,
};
#[cfg(feature = "test-support")]
pub use vendor_auth_probe::{
    CredentialPublicationHooks, replace_selected_cli_credential_with_hooks_for_test,
    replace_selected_cli_credential_with_interleaving_for_test,
};

mod advisory;
#[cfg(feature = "test-support")]
pub use advisory::AdvisoryPublicationStep;
mod cli_driver;
pub mod conflict_delivery;
pub use cli_driver::{
    ANTHROPIC_BASE_URL_KEY, AgentCliDriver, AgentCliStream, AgentLaunchRequest, AgentResumeRequest,
    CLAUDE_CODE_CLI_VERSION, CODEX_CLI_VERSION, ClaudeCodeDriver, CliRecordRetention,
    CliRecordSequence, CodexDriver, CodexLocalProvider, GuestCommandSpec, GuestStdinMode,
    MAX_AVAILABLE_MODELS, MAX_CLI_STREAM_BYTES, MAX_CLI_STREAM_EVENT_BYTES, MAX_CLI_STREAM_RECORDS,
    MAX_GUEST_ENVIRONMENT_ENTRIES, MAX_GUEST_ENVIRONMENT_VALUE_BYTES, PoolSwitchOutcome,
    cli_record_retention, completed_session_from_cli_output, final_agent_reply,
    limit_signal_from_cli_output, limited_session_from_cli_output, reported_usage_from_cli_output,
    terminal_limit_signal_from_cli_output, unknown_cli_event_sha256, validate_guest_run_input,
};
mod account_pool;
pub mod guest_mcp;
pub mod microvm;
mod model_lanes;
mod run_lifecycle;
mod session_event_sequence;
pub use account_pool::{
    AccountLease, AccountLeaseGuard, AccountPool, AccountPoolClock, CoolingUntil,
    DEFAULT_MODEL_ACCOUNT_CONCURRENCY_CAP, MAX_POOL_BACKOFF_MS, MIN_POOL_BACKOFF_MS, ModelAccount,
    PoolAccountStatus, PoolAdmission, PoolPackage, SystemAccountPoolClock,
};
pub use model_lanes::{
    ApiKeyLane, LaneDispatch, LaneDispatcher, LaneHealth, LaneLaunch, LaneObservation,
    LaneProvenance, LocalInferenceLane, LocalModelEndpoint, ModelLaneAdapter, ModelLaneRunner,
    ModelRunFuture, ModelRunOutcome, ModelVendor, SubscriptionLane, injected_subscription_launch,
    validate_api_model_endpoint,
};
pub use run_lifecycle::{
    AgentEnvironmentCommand, AgentEnvironmentRun, AgentRunFuture, AgentRunner, DirectProcessRunner,
    GuestLaunchProfile, GuestMcpAdmission, GuestRunLaunch, MAX_LIMIT_ATTEMPTS,
    MicroVmBackendHandle, PreparedEnvironmentKey, RETAINED_AUTHOR_WORKTREE_LIMIT,
    ReconcileObservation, ReconcileReport, RepositoryLeaseScope, RunContext, RunHandle, RunLaunch,
    RunLifecycle, RunStartFence, RunTransition, RunnerControlFrame, RunnerExitEvidence,
    RunnerLiveness, RunnerOutputFrame, RunnerOutputStream, RunnerStopProof, RunnerStopReport,
    RunnerStopVerdict, apply_run_transition,
};
