use crate::agent_author::{
    AuthorArtifact, AuthorArtifactUnavailableReason, AuthorPublishOutcome, GitAuthor,
    author_artifact, parse_author_task, prepare_author_worktree, prepare_reviewer_worktree,
    publish_author_run,
};
use crate::agent_bus::BusService;
#[cfg(feature = "test-support")]
use crate::agent_environment::AgentEnvironmentPlan;
use crate::agent_environment::{runtime_environment_plan, stage_agent_environment};
use crate::agent_history::AgentHistoryService;
use crate::agent_run_accounts::{model_family, tool_for_cli};
use crate::agent_run_credential::InjectedCredentials;
use crate::agent_run_launch::RunLaunchConfig;
use crate::dispatch_backoff::DispatchBackoff;
use crate::isolation_backend::{IsolationBackend, MicroVmDetection, MicroVmRedetector};
use crate::jobs::{GitScheduler, MutationInterruption};
use crate::lease_gate::{LeaseMutationAdmission, map_lease_error};
use crate::local_checks::WorktreeDirectoryIdentity;
use crate::repository_scope::{GrantSource, RepositoryScope, repository_identity_from_directory};
use crate::stack_mutation::execute_guarded_stack_mutation;
use agents::guest_mcp::effective_configuration_digest;
use agents::microvm::overlay::ScratchLayer;
use agents::microvm::session::{McpHostChannel, SelectedCliProfile};
use agents::{
    ANTHROPIC_BASE_URL_KEY, AccountLeaseGuard, AgentCliDriver, AgentEnvironmentCommand,
    AgentEnvironmentRun, AgentLaunchRequest, AgentResumeRequest, AgentRunFuture, ClaudeCodeDriver,
    CodexDriver, GuestMcpAdmission, LaneDispatcher, LaneLaunch, PoolAdmission, PoolPackage,
    PublicationPermit, RunnerControlFrame, RunnerExitEvidence, RunnerLiveness, RunnerOutputFrame,
    RunnerOutputStream, validate_guest_run_input,
};
use agents::{
    AgentRunner, LeaseError, LeaseService, MAX_LIMIT_ATTEMPTS, RepositoryLeaseFence,
    RepositoryLeasePermit, RepositoryLeaseScope, RepositoryLeaseStatus, RunContext, RunHandle,
    RunLifecycle, RunStartFence, RunTransition, RunnerStopProof, RunnerStopReport,
    RunnerStopVerdict, WorktreeAuthority, apply_run_transition,
};
use git_engine::{
    AgentWorktreeIdentity, WorktreeBranch, agent_worktree_path, current_worktree_branch,
    current_worktree_path, inspect_agent_worktree, inspect_agent_worktree_pinned, list_worktrees,
    validate_agent_worktree_directory,
};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentHistoryRejection, AgentRunError, AgentRunOutputInvalidCause, AgentRunRequestField,
    AgentToolingRejection, ConflictAgentRefusal, Error, InvalidRequestSite, MicroVmRefusal,
    MicroVmStage, Result,
};
use shared_types::AgentCli;
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::agent_bus::{
    BusDeliveryId, BusMailbox, BusPage, BusPageRequest, BusPrincipalId, MailboxMode,
};
use shared_types::agent_history::{AgentArtifact, AgentArtifactChunk, AgentRunDetail};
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
use shared_types::agent_tooling::{AgentRole, McpServerActivation, RoleToolTemplate, RunToolGrant};
use shared_types::agent_tooling::{
    CliSessionId, LimitSignal, ModelField, TOOL_TEXT_REDACTION, ToolTextCredentialPrefix,
    is_cli_session_key, is_tool_credential_key, tool_text_credential_cut,
};
use shared_types::microvm::MicroVmState;
use shared_types::microvm::SessionDescription;
use shared_types::microvm::{EGRESS_HTTPS_PORT, EgressDenyReason, EgressHost, GuestExit};
use shared_types::remote_workers::WorkerOutcome;
use shared_types::repository_configuration::{
    EffectiveConfiguration, ResolutionContext, resolve_configuration,
};
use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry};
use std::fs::File;
use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::pin::Pin;
#[cfg(feature = "test-support")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use store::{
    AGENT_RUN_PAGE_LIMIT, AgentArtifactWriteInput, AgentEgressAllowedRecordInput,
    AgentEgressDenialRecordInput, AgentRunRecord, SqlStore, list_server_activations,
    matching_tool_approvals,
};

use tokio::sync::{Mutex as AsyncMutex, Notify, watch};

use crate::repository_leases::{RepositoryLocalLeaseBackend, RepositoryLocalLeasePermit};
use crate::repository_scope::RepositoryAdmission;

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
const RUN_OUTPUT_ARTIFACT_KIND: &str = "run-output";
const GUEST_SERIAL_ARTIFACT_KIND: &str = "guest-serial-tail";
const CLI_STDERR_ARTIFACT_KIND: &str = "cli-stderr-tail";
const RELAY_TRANSPORT_ARTIFACT_KIND: &str = "relay-transport-cause";
const GUEST_OUTPUT_CAUSE_ARTIFACT_KIND: &str = "guest-output-cause";
const FINAL_TAIL_ARTIFACT_SUFFIX: &str = "-final";
const RUN_OUTPUT_ARTIFACT_READ_BYTES: u32 = MAX_AGENT_RUN_TEXT_BYTES as u32;
const CLI_USAGE_FIELD: &str = "usage";
const TURN_FAILED_EVENT_MARKER: &str = "\"turn.failed\"";
const TURN_FAILED_EVENT_TYPE: &str = "turn.failed";
const CLI_EVENT_TYPE_FIELD: &str = "type";
const CLI_EVENT_ERROR_MESSAGE_POINTER: &str = "/error/message";
const CLI_EVENT_MESSAGE_FIELD: &str = "message";
const SUCCESS_PROCESS_EXIT_CODE: u8 = 0;
const SUCCESS_GUEST_EXIT_CODE: i32 = 0;
const QUEUE_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
const QUEUE_IDLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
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
#[cfg(feature = "test-support")]
const TEST_DIRECT_RUNNER_ENVIRONMENT: &str = "GITVANE_TEST_DIRECT_AGENT_RUNNER";
#[cfg(feature = "test-support")]
const TEST_DIRECT_RUNNER_ENABLED: &str = "1";
pub const AGENT_RUN_REPLAY_CAPACITY: u32 = AGENT_RUN_PAGE_LIMIT;

#[derive(Debug)]
pub enum AgentRunCleanup {
    Removed(AgentRun),
    AlreadyAbsent(AgentRun),
}

struct LocalRunStartFence {
    permit: Arc<RepositoryLocalLeasePermit>,
    admission: Arc<RepositoryAdmission>,
}

impl RunStartFence for LocalRunStartFence {
    fn publish(&self, operation: &mut dyn FnMut() -> Result<()>) -> Result<()> {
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
}

#[cfg(feature = "test-support")]
pub fn local_run_start_fence_for_test(
    permit: Arc<RepositoryLocalLeasePermit>,
    admission: Arc<RepositoryAdmission>,
) -> Arc<dyn RunStartFence> {
    Arc::new(LocalRunStartFence { permit, admission })
}

fn inbox_wake_input(model: ModelField) -> Result<AgentRunInput> {
    Ok(AgentRunInput::new(BoundedText::new(INBOX_WAKE_PROMPT.to_owned())?, Vec::new())?
        .with_provider_model(model))
}

#[derive(Debug)]
enum DoorbellOutcome {
    Delivered,
    RunEnded,
    Failed(RunFailure),
}

struct McpHostExitSignal {
    ended: AtomicBool,
    relay_exited: AtomicBool,
    relay_attached: watch::Sender<Option<tokio::time::Instant>>,
    relay_closed: Arc<RelayExitSignal>,
    setup_failed: AtomicBool,
    stderr_tail: Arc<AsyncMutex<Vec<u8>>>,
    transport_cause: Arc<AsyncMutex<Option<Vec<u8>>>>,
    diagnostic: AsyncMutex<Option<CliExitDiagnostic>>,
    diagnostic_ready: AtomicBool,
    diagnostic_notify: Notify,
    notify: Notify,
}

impl McpHostExitSignal {
    fn mark(&self, relay_exited: bool) {
        self.relay_exited.store(relay_exited, Ordering::Release);
        self.ended.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    fn mark_setup_failed(&self) {
        self.setup_failed.store(true, Ordering::Release);
        self.mark(false);
    }
}

async fn retain_mcp_transport_cause(signal: &McpHostExitSignal, error: &Error) {
    *signal.transport_cause.lock().await = Some(error.to_string().into_bytes());
}

enum InboxWorkerOutcome {
    Finished,
    Failed(RunFailure),
    TerminalError(Error),
}

async fn mcp_host_resolution(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<Option<DoorbellOutcome>> {
    if !mcp_host_ends_retry(signal) {
        return Ok(None);
    }
    if signal.setup_failed.load(Ordering::Acquire) {
        tokio::select! {
            biased;
            result = handle.terminal_waiter() => result?,
            _ = tokio::time::sleep(MCP_RELAY_EXIT_GRACE) => {}
        }
    }
    let liveness = handle.inspect_micro_vm().await?;
    if matches!(
        &liveness,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: SUCCESS_GUEST_EXIT_CODE }
                | GuestExit::SubscriptionRefreshFailed
        ))
    ) {
        return Ok(Some(DoorbellOutcome::RunEnded));
    }
    if let Some(failure) = guest_exit_failure(handle, signal, &liveness).await? {
        return Ok(Some(DoorbellOutcome::Failed(failure)));
    }
    Ok(Some(DoorbellOutcome::Failed(relay_failure_for_liveness(signal, &liveness))))
}

async fn expired_doorbell_outcome(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
    failure: RunFailure,
) -> Result<DoorbellOutcome> {
    if let Some(outcome) = mcp_host_resolution(handle, signal).await? {
        return Ok(outcome);
    }
    if !relay_closed(signal) {
        if let Ok(result) =
            tokio::time::timeout(MCP_RELAY_EXIT_GRACE, handle.terminal_waiter()).await
        {
            result?;
            return terminal_doorbell_outcome(handle, signal).await;
        }
        if let Some(outcome) = mcp_host_resolution(handle, signal).await? {
            return Ok(outcome);
        }
        if !relay_closed(signal) {
            return Ok(DoorbellOutcome::Failed(failure));
        }
    }
    let settle = async {
        loop {
            let notified = signal.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(outcome) = mcp_host_resolution(handle, signal).await? {
                return Ok(outcome);
            }
            tokio::select! {
                biased;
                result = handle.terminal_waiter() => {
                    result?;
                    return terminal_doorbell_outcome(handle, signal).await;
                }
                _ = &mut notified => {}
            }
        }
    };
    match tokio::time::timeout(INBOX_OUTPUT_SETTLEMENT_TIMEOUT + MCP_RELAY_EXIT_GRACE, settle).await
    {
        Ok(outcome) => outcome,
        Err(_) => {
            if let Some(outcome) = mcp_host_resolution(handle, signal).await? {
                return Ok(outcome);
            }
            let liveness = handle.inspect_micro_vm().await?;
            if matches!(
                &liveness,
                RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                    code: SUCCESS_GUEST_EXIT_CODE
                }))
            ) {
                return Ok(DoorbellOutcome::RunEnded);
            }
            if let Some(failure) = guest_exit_failure(handle, signal, &liveness).await? {
                return Ok(DoorbellOutcome::Failed(failure));
            }
            Ok(DoorbellOutcome::Failed(relay_failure_for_liveness(signal, &liveness)))
        }
    }
}

struct DoorbellProgress {
    attempts: u64,
    first_attempt: Option<tokio::time::Instant>,
    last_error: Option<Error>,
}

impl std::fmt::Display for DoorbellProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "attempts={}", self.attempts)?;
        match self.first_attempt {
            Some(first_attempt) => {
                write!(f, " elapsed_ms={}", first_attempt.elapsed().as_millis())?
            }
            None => write!(f, " elapsed_ms=none")?,
        }
        match &self.last_error {
            Some(error) => write!(f, " last_error={:?}", error.to_string()),
            None => write!(f, " last_error=none"),
        }
    }
}

fn doorbell_deadline(
    first_attempt: tokio::time::Instant,
    attached_at: Option<tokio::time::Instant>,
) -> tokio::time::Instant {
    match attached_at {
        Some(attached_at) => attached_at.max(first_attempt) + INBOX_RELAY_BIND_WINDOW,
        None => first_attempt + INBOX_RELAY_ATTACH_WINDOW,
    }
}

fn doorbell_deadline_passed(
    first_attempt: Option<tokio::time::Instant>,
    signal: &McpHostExitSignal,
) -> bool {
    first_attempt.is_some_and(|first_attempt| {
        tokio::time::Instant::now()
            >= doorbell_deadline(first_attempt, *signal.relay_attached.borrow())
    })
}

async fn doorbell_deadline_elapsed(
    first_attempt: Option<tokio::time::Instant>,
    signal: &McpHostExitSignal,
) {
    let Some(first_attempt) = first_attempt else {
        return std::future::pending().await;
    };
    let mut attached = signal.relay_attached.subscribe();
    loop {
        let deadline = doorbell_deadline(first_attempt, *attached.borrow_and_update());
        tokio::select! {
            biased;
            Ok(()) = attached.changed() => {}
            () = tokio::time::sleep_until(deadline) => return,
        }
    }
}

async fn send_inbox_doorbell_live(
    handle: &RunHandle,
    mcp_host_exit: &McpHostExitSignal,
    fence: RepositoryLeaseFence,
    revision: u64,
) -> Result<DoorbellOutcome> {
    let mut progress = DoorbellProgress {
        attempts: INBOX_DOORBELL_ATTEMPTS_START,
        first_attempt: None,
        last_error: None,
    };
    let outcome =
        deliver_inbox_doorbell(handle, mcp_host_exit, fence, revision, &mut progress).await;
    if matches!(outcome, Ok(DoorbellOutcome::Delivered)) {
        return outcome;
    }
    let cause = match &outcome {
        Ok(undelivered) => format!("{undelivered:?}"),
        Err(error) => error.to_string(),
    };
    eprintln!(
        "agent inbox doorbell undelivered: cause={cause:?} relay_attached={} {progress}",
        mcp_host_exit.relay_attached.borrow().is_some(),
    );
    outcome
}

async fn deliver_inbox_doorbell(
    handle: &RunHandle,
    mcp_host_exit: &McpHostExitSignal,
    fence: RepositoryLeaseFence,
    revision: u64,
    progress: &mut DoorbellProgress,
) -> Result<DoorbellOutcome> {
    let mut next_attempt = tokio::time::Instant::now();
    let mut retry_interval = INBOX_DOORBELL_RETRY_INTERVAL;
    loop {
        let notified = mcp_host_exit.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if relay_end_evidence(mcp_host_exit) {
            return expired_doorbell_outcome(handle, mcp_host_exit, relay_failure(mcp_host_exit))
                .await;
        }
        if doorbell_deadline_passed(progress.first_attempt, mcp_host_exit) {
            return relay_bind_deadline_outcome(handle, mcp_host_exit).await;
        }
        if let Some(outcome) = mcp_host_resolution(handle, mcp_host_exit).await? {
            if matches!(outcome, DoorbellOutcome::RunEnded)
                && doorbell_deadline_passed(progress.first_attempt, mcp_host_exit)
            {
                return relay_bind_deadline_outcome(handle, mcp_host_exit).await;
            }
            return Ok(outcome);
        }
        let attempt_at = next_attempt;
        let first_attempt = progress.first_attempt;
        tokio::select! {
            biased;
            result = handle.terminal_waiter() => {
                result?;
                if doorbell_deadline_passed(progress.first_attempt, mcp_host_exit) {
                    return relay_bind_deadline_outcome(handle, mcp_host_exit).await;
                }
                return settled_terminal_doorbell_outcome(handle, mcp_host_exit).await;
            }
            _ = &mut notified => {}
            () = doorbell_deadline_elapsed(first_attempt, mcp_host_exit) => {
                return relay_bind_deadline_outcome(handle, mcp_host_exit).await;
            }
            result = async {
                tokio::time::sleep_until(attempt_at).await;
                if relay_closed(mcp_host_exit) {
                    std::future::pending().await
                } else {
                    let started_at = tokio::time::Instant::now();
                    (started_at, handle.send_inbox_doorbell(fence, revision).await)
                }
            } => {
                let (attempt_started, result) = result;
                progress.attempts += 1;
                progress.first_attempt.get_or_insert(attempt_started);
                match result {
                    Ok(()) => return Ok(DoorbellOutcome::Delivered),
                    Err(error) => {
                        let error = progress.last_error.insert(error);
                        if relay_end_evidence(mcp_host_exit) {
                            return expired_doorbell_outcome(
                                handle,
                                mcp_host_exit,
                                relay_failure(mcp_host_exit),
                            ).await;
                        }
                        if !relay_not_bound(error) {
                            return Ok(DoorbellOutcome::Failed(inbox_run_failure(error)));
                        }
                        if doorbell_deadline_passed(progress.first_attempt, mcp_host_exit) {
                            return relay_bind_deadline_outcome(handle, mcp_host_exit).await;
                        }
                        if let Some(outcome) = mcp_host_resolution(handle, mcp_host_exit).await? {
                            if matches!(outcome, DoorbellOutcome::RunEnded)
                                && doorbell_deadline_passed(progress.first_attempt, mcp_host_exit)
                            {
                                return relay_bind_deadline_outcome(handle, mcp_host_exit).await;
                            }
                            return Ok(outcome);
                        }
                        next_attempt = tokio::time::Instant::now() + retry_interval;
                        retry_interval = retry_interval.saturating_mul(2).min(INBOX_DOORBELL_MAX_RETRY_INTERVAL);
                    }
                }
            }
        }
    }
}

async fn relay_bind_deadline_outcome(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<DoorbellOutcome> {
    let outcome =
        expired_doorbell_outcome(handle, signal, RunFailure::InboxRelayUnavailable).await?;
    if matches!(&outcome, DoorbellOutcome::RunEnded)
        && matches!(
            handle.inspect_micro_vm().await?,
            RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                GuestExit::SubscriptionRefreshFailed
            ))
        )
    {
        return Ok(DoorbellOutcome::RunEnded);
    }
    Ok(match outcome {
        DoorbellOutcome::Failed(
            failure @ (RunFailure::InboxRelayExited { .. }
            | RunFailure::AgentCliExited { .. }
            | RunFailure::RunnerHostRejected { .. }),
        ) => DoorbellOutcome::Failed(failure),
        _ => DoorbellOutcome::Failed(RunFailure::InboxRelayUnavailable),
    })
}

async fn terminal_doorbell_outcome(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<DoorbellOutcome> {
    let liveness = handle.inspect_micro_vm().await?;
    if matches!(
        &liveness,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: SUCCESS_GUEST_EXIT_CODE }
                | GuestExit::SubscriptionRefreshFailed
        ))
    ) {
        return Ok(DoorbellOutcome::RunEnded);
    }
    if let Some(failure) = guest_exit_failure(handle, signal, &liveness).await? {
        return Ok(DoorbellOutcome::Failed(failure));
    }
    if relay_end_evidence(signal) || signal.setup_failed.load(Ordering::Acquire) {
        return Ok(DoorbellOutcome::Failed(relay_failure_for_liveness(signal, &liveness)));
    }
    Ok(DoorbellOutcome::RunEnded)
}

async fn settled_terminal_doorbell_outcome(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<DoorbellOutcome> {
    let notified = signal.notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if !matches!(
        handle.inspect_micro_vm().await?,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
            code: SUCCESS_GUEST_EXIT_CODE
        }))
    ) && !relay_end_evidence(signal)
        && !signal.setup_failed.load(Ordering::Acquire)
    {
        let _ = tokio::time::timeout(MCP_RELAY_EXIT_GRACE, &mut notified).await;
    }
    terminal_doorbell_outcome(handle, signal).await
}

async fn terminal_inbox_failure(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<Option<RunFailure>> {
    match settled_terminal_doorbell_outcome(handle, signal).await? {
        DoorbellOutcome::Failed(failure) => Ok(Some(failure)),
        DoorbellOutcome::RunEnded => Ok(None),
        DoorbellOutcome::Delivered => Err(persistence()),
    }
}

fn relay_closed(signal: &McpHostExitSignal) -> bool {
    signal.relay_closed.reason().is_some()
}

fn relay_end_evidence(signal: &McpHostExitSignal) -> bool {
    signal.relay_exited.load(Ordering::Acquire) || relay_closed(signal)
}

fn mcp_host_ends_retry(signal: &McpHostExitSignal) -> bool {
    signal.ended.load(Ordering::Acquire)
        && (relay_end_evidence(signal) || signal.setup_failed.load(Ordering::Acquire))
}

fn relay_failure(signal: &McpHostExitSignal) -> RunFailure {
    if relay_end_evidence(signal) {
        RunFailure::InboxRelayExited { reason: signal.relay_closed.reason() }
    } else {
        RunFailure::InboxRelayUnavailable
    }
}

fn relay_failure_for_liveness(signal: &McpHostExitSignal, liveness: &RunnerLiveness) -> RunFailure {
    match liveness {
        RunnerLiveness::Alive => relay_failure(signal),
        RunnerLiveness::Exited(exit) => exit.run_failure(),
        RunnerLiveness::Fenced | RunnerLiveness::Unknown => RunFailure::RunnerLost,
    }
}

async fn guest_exit_failure(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
    liveness: &RunnerLiveness,
) -> Result<Option<RunFailure>> {
    let RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code { code })) = liveness
    else {
        return Ok(None);
    };
    if *code == SUCCESS_GUEST_EXIT_CODE {
        return Ok(None);
    }
    tokio::time::timeout(INBOX_OUTPUT_SETTLEMENT_TIMEOUT, async {
        loop {
            let notified = signal.diagnostic_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if signal.diagnostic_ready.load(Ordering::Acquire) {
                break;
            }
            notified.await;
        }
    })
    .await
    .map_err(|_| {
        run_error(AgentRunError::OutputTerminalMissing { run_id: handle.run_id().to_hex() })
    })?;
    let output_diagnostic = signal.diagnostic.lock().await.clone();
    let diagnostic = match output_diagnostic {
        Some(diagnostic) => Some(diagnostic),
        None => {
            let stderr = signal.stderr_tail.lock().await;
            let text = String::from_utf8_lossy(&stderr);
            text.lines().rev().find(|line| !line.trim().is_empty()).and_then(bounded_cli_diagnostic)
        }
    };
    Ok(Some(RunFailure::AgentCliExited {
        code: *code,
        diagnostic,
        stderr_tail: bounded_cli_stderr_tail(&signal.stderr_tail.lock().await)?,
        relay_reason: signal.relay_closed.reason(),
    }))
}

#[cfg(feature = "test-support")]
pub fn inbox_relay_attach_window_for_test() -> std::time::Duration {
    INBOX_RELAY_ATTACH_WINDOW
}

#[cfg(feature = "test-support")]
pub fn inbox_relay_bind_window_for_test() -> std::time::Duration {
    INBOX_RELAY_BIND_WINDOW
}

fn finish_inbox_subscription(
    bus: &crate::agent_bus::BusService,
    subscription_id: u64,
) -> Result<()> {
    let mut remaining = INBOX_SUBSCRIPTION_CLEANUP_ATTEMPTS;
    loop {
        match bus.finish_subscription(subscription_id) {
            Ok(()) => return Ok(()),
            Err(error) => {
                remaining -= 1;
                if remaining == 0 {
                    return Err(error);
                }
            }
        }
    }
}

fn inbox_run_failure(error: &Error) -> RunFailure {
    match error.root_cause() {
        Error::MicroVmHostRejected { cause } => {
            RunFailure::RunnerHostRejected { cause: cause.clone() }
        }
        Error::MicroVmRefused {
            stage,
            reason: MicroVmRefusal::GuestProtocolVersionSkew { .. },
        } => RunFailure::RunnerHostRejected {
            cause: Box::new(shared_errors::HostFailureCause::from_error(error, *stage)),
        },
        Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestProtocol, .. } => {
            RunFailure::InboxProtocolRejected
        }
        _ => RunFailure::InboxDeliveryFailed,
    }
}

fn relay_not_bound(error: &Error) -> bool {
    matches!(
        error.root_cause(),
        Error::MicroVmRefused {
            reason: MicroVmRefusal::InboxDoorbellDeliveryFailed {
                exit_code: INBOX_RELAY_NOT_BOUND_EXIT_CODE,
            },
            ..
        }
    )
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunProvenance {
    Local,
    ThirdParty,
}

pub fn require_isolation(kind: RunKind, provenance: RunProvenance) -> Result<IsolationClass> {
    Ok(match (kind, provenance) {
        #[cfg(feature = "test-support")]
        (RunKind::LocalTask, RunProvenance::Local) => IsolationClass::DirectProcess,
        _ => IsolationClass::MicroVm,
    })
}

struct LiveRun {
    handle: Arc<RunHandle>,
    runner: Arc<dyn AgentRunner>,
    lifecycle: Arc<RunLifecycle>,
    output_slot: Arc<OutputSlot>,
    permit: Arc<RepositoryLocalLeasePermit>,
    repository_id: String,
    kind: RunKind,
    required_isolation: IsolationClass,
    repository_path: String,
    account_lease: Option<AccountLeaseGuard>,
    account_package: Option<PoolPackage>,
    subscription_cli: bool,
}

struct OutputSlot {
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
    notify: Notify,
    consumed: AtomicBool,
    finished: AtomicBool,
    pending_inbox_failure_stop: AtomicBool,
    stop_output: AtomicBool,
    stop_output_notify: Notify,
}

fn guest_serial_artifact(
    slot: &OutputSlot,
    handle: &RunHandle,
    run_id: AgentRunId,
) -> Result<Option<AgentArtifactWriteInput>> {
    let Some(bytes) = handle.console_tail()? else {
        return Ok(None);
    };
    validate_guest_serial_tail(run_id, &bytes)?;
    Ok(Some(AgentArtifactWriteInput {
        kind: slot.serial_artifact_kind.clone(),
        bytes,
        created_at_ms: now_ms()?,
    }))
}

pub fn validate_guest_serial_tail(run_id: AgentRunId, bytes: &[u8]) -> Result<()> {
    if bytes.len() > agents::microvm::backend::CONSOLE_TAIL_BYTES {
        return Err(output_invalid(run_id, AgentRunOutputInvalidCause::GuestSerialTailTooLarge));
    }
    Ok(())
}

const ESCAPE_PREFIX: char = '\\';
const HEX_ESCAPE_DIGITS: usize = 2;
const UNICODE_ESCAPE_DIGITS: usize = 4;
const HEX_RADIX: u32 = 16;

fn hex_escape(text: &str, digits: usize) -> Option<(char, &str)> {
    let (hex, tail) = text.split_at_checked(digits)?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(hex, HEX_RADIX).ok()?).map(|decoded| (decoded, tail))
}

fn decoded_escape(after: &str) -> Option<(char, &str)> {
    if let Some(text) = after.strip_prefix('u') {
        hex_escape(text, UNICODE_ESCAPE_DIGITS)
    } else {
        hex_escape(after.strip_prefix('x')?, HEX_ESCAPE_DIGITS)
    }
}

fn unescaped_view(line: &str) -> String {
    let mut view = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(character) = rest.chars().next() {
        if character != ESCAPE_PREFIX {
            view.push(character);
            rest = &rest[character.len_utf8()..];
            continue;
        }
        let after = rest.trim_start_matches(ESCAPE_PREFIX);
        match decoded_escape(after) {
            Some((decoded, tail)) => {
                view.push(decoded);
                rest = tail;
            }
            None => rest = after,
        }
    }
    view
}

fn credential_cut(line: &str) -> Option<usize> {
    let literal = tool_text_credential_cut(line);
    let escaped = line
        .find(ESCAPE_PREFIX)
        .filter(|_| tool_text_credential_cut(&unescaped_view(line)).is_some());
    match (literal, escaped) {
        (Some(literal), Some(escaped)) => Some(literal.min(escaped)),
        (literal, escaped) => literal.or(escaped),
    }
}

fn redact_credentials(line: &str) -> String {
    match credential_cut(line) {
        Some(cut) => format!("{}{TOOL_TEXT_REDACTION}", &line[..cut]),
        None => line.to_owned(),
    }
}

fn bounded_cli_diagnostic(text: &str) -> Option<CliExitDiagnostic> {
    let mut bounded = String::new();
    let safe = text.trim().split('\n').map(redact_credentials).collect::<Vec<_>>().join("\n");
    for character in safe.chars() {
        if character.is_control() {
            continue;
        }
        if bounded.len() + character.len_utf8() > MAX_CLI_EXIT_DIAGNOSTIC_BYTES {
            break;
        }
        bounded.push(character);
    }
    if bounded.is_empty() {
        return None;
    }
    CliExitDiagnostic::try_from(bounded).ok()
}

fn bounded_cli_stderr_tail(bytes: &[u8]) -> Result<Option<CliStderrTail>> {
    let text: String = String::from_utf8_lossy(bytes)
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect();
    let safe = text.lines().map(redact_credentials).collect::<Vec<_>>().join("\n");
    let mut start = safe.len().saturating_sub(MAX_CLI_STDERR_TAIL_BYTES);
    while !safe.is_char_boundary(start) {
        start += 1;
    }
    let tail = &safe[start..];
    if tail.trim().is_empty() {
        return Ok(None);
    }
    CliStderrTail::try_from(tail.to_owned()).map(Some)
}

#[cfg(feature = "test-support")]
pub fn bounded_cli_stderr_tail_for_test(bytes: &[u8]) -> Result<Option<CliStderrTail>> {
    bounded_cli_stderr_tail(bytes)
}

fn last_turn_failed_message(output: &str) -> Option<CliExitDiagnostic> {
    let mut last = None;
    for line in output.lines() {
        if !line.trim_start().starts_with('{') || !line.contains(TURN_FAILED_EVENT_MARKER) {
            continue;
        }
        let Some(record) = serde_json::from_str::<serde_json::Value>(line).ok() else {
            continue;
        };
        if record.get(CLI_EVENT_TYPE_FIELD).and_then(serde_json::Value::as_str)
            == Some(TURN_FAILED_EVENT_TYPE)
        {
            let message = record
                .pointer(CLI_EVENT_ERROR_MESSAGE_POINTER)
                .or_else(|| record.get(CLI_EVENT_MESSAGE_FIELD))
                .and_then(serde_json::Value::as_str);
            if let Some(message) = message {
                last = bounded_cli_diagnostic(message);
            }
        }
    }
    last
}

async fn failure_artifacts(
    slot: &OutputSlot,
    handle: &RunHandle,
    run_id: AgentRunId,
    persisted_digests: &HashMap<String, String>,
) -> Result<Option<(PathBuf, Vec<AgentArtifactWriteInput>)>> {
    let Some(root) = &slot.artifact_root else {
        return Ok(None);
    };
    let mut artifacts = Vec::new();
    if let Some(bytes) = slot.failure_output.lock().await.clone() {
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.artifact_kind.clone(),
                bytes,
                created_at_ms: now_ms()?,
            },
        );
    }
    let stderr = slot.stderr_tail.lock().await.clone();
    if !stderr.is_empty() {
        let output = bounded_failed_output(run_id, &[], &stderr, 0, true, false, false)?;
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.stderr_artifact_kind.clone(),
                bytes: output.text().as_str().as_bytes().to_vec(),
                created_at_ms: now_ms()?,
            },
        );
    }
    if let Some(cause) = slot.transport_cause.lock().await.clone() {
        let output = bounded_failed_output(run_id, &[], &cause, 0, true, false, false)?;
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.transport_artifact_kind.clone(),
                bytes: output.text().as_str().as_bytes().to_vec(),
                created_at_ms: now_ms()?,
            },
        );
    }
    if let Some(cause) = slot.output_cause.lock().await.clone() {
        let output = bounded_failed_output(run_id, &[], &cause, 0, true, false, false)?;
        push_changed_failure_artifact(
            &mut artifacts,
            persisted_digests,
            AgentArtifactWriteInput {
                kind: slot.output_cause_artifact_kind.clone(),
                bytes: output.text().as_str().as_bytes().to_vec(),
                created_at_ms: now_ms()?,
            },
        );
    }
    if let Some(serial) = guest_serial_artifact(slot, handle, run_id)? {
        push_changed_failure_artifact(&mut artifacts, persisted_digests, serial);
    }
    if artifacts.is_empty() {
        return Ok(None);
    }
    Ok(Some((root.clone(), artifacts)))
}

async fn validated_failure_artifacts(
    slot: &OutputSlot,
    handle: &RunHandle,
    run_id: AgentRunId,
    persisted_digests: &HashMap<String, String>,
    failure: RunFailure,
) -> Result<(RunFailure, Option<(PathBuf, Vec<AgentArtifactWriteInput>)>)> {
    match failure_artifacts(slot, handle, run_id, persisted_digests).await {
        Ok(artifacts) => Ok((failure, artifacts)),
        Err(Error::AgentRun { reason: AgentRunError::OutputInvalid { cause, .. } }) => {
            let failure = match failure {
                existing @ (RunFailure::OutputInvalid { .. }
                | RunFailure::RunnerHostRejected { .. }) => existing,
                _ => RunFailure::OutputInvalid { cause },
            };
            Ok((failure, None))
        }
        Err(error) => Err(error),
    }
}

fn push_changed_failure_artifact(
    artifacts: &mut Vec<AgentArtifactWriteInput>,
    persisted_digests: &HashMap<String, String>,
    mut artifact: AgentArtifactWriteInput,
) {
    if let Some(digest) = persisted_digests.get(&artifact.kind) {
        if format!("{:x}", Sha256::digest(&artifact.bytes)) == *digest {
            return;
        }
        artifact.kind.push_str(FINAL_TAIL_ARTIFACT_SUFFIX);
    }
    artifacts.push(artifact);
}

async fn retained_output_artifacts(
    history: &AgentHistoryService,
    run_id: AgentRunId,
    kinds: &[String],
) -> Result<Vec<Option<AgentArtifact>>> {
    let mut candidates = vec![(None, None); kinds.len()];
    let mut cursor = None;
    loop {
        let detail = history.detail(run_id, None, cursor, AGENT_RUN_PAGE_LIMIT).await?;
        for artifact in detail.artifacts {
            let final_kind = artifact.kind.strip_suffix(FINAL_TAIL_ARTIFACT_SUFFIX);
            let kind = final_kind.map_or(artifact.kind.as_str(), |kind| kind);
            if let Some(index) = kinds.iter().position(|candidate| candidate == kind) {
                let candidate = if final_kind.is_some() {
                    &mut candidates[index].1
                } else {
                    &mut candidates[index].0
                };
                if candidate.replace(artifact).is_some() {
                    return Err(persistence());
                }
            }
        }
        match detail.next_artifact_id {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(candidates.into_iter().map(|(initial, final_tail)| final_tail.or(initial)).collect())
}

#[cfg(feature = "test-support")]
pub struct RunGate {
    pub reached: Notify,
    pub release: Notify,
}

struct RunGrant {
    permit: Arc<RepositoryLocalLeasePermit>,
    admission: Arc<RepositoryAdmission>,
    repository_path: String,
    owner: String,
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
    pool_family: Option<String>,
    pool_wait_for_cooling: bool,
    admission: Arc<Mutex<()>>,
    reconciled: Arc<AtomicBool>,
    reconcile_lock: Arc<AsyncMutex<()>>,
    dispatch_lock: Arc<AsyncMutex<()>>,
    queue_worker_started: Arc<AtomicBool>,
    queue_notify: Arc<Notify>,
    settlement_notify: Arc<Notify>,
    queue_lifetime: Arc<()>,
    command_run_ids: Option<Arc<Mutex<HashSet<AgentRunId>>>>,
    launch: Arc<Mutex<RunLaunchConfig>>,
    reload_launch_from_store: bool,
    backend: Arc<watch::Sender<IsolationBackend>>,
    micro_vm_redetector: Option<Arc<MicroVmRedetector>>,
    redetect_lock: Arc<Mutex<()>>,
    mcp_host: Option<Arc<dyn RunMcpHost>>,
    injected_credentials: InjectedCredentials,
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
    idle_wakes: Arc<AsyncMutex<HashSet<AgentRunId>>>,
    dispatch_backoff: Arc<AsyncMutex<DispatchBackoff>>,
    history_root: Option<PathBuf>,
    #[cfg(feature = "test-support")]
    environment_plan_override: Option<(AgentEnvironmentPlan, PathBuf)>,
    granted_only: bool,
    paused_proofs: Arc<AsyncMutex<HashMap<AgentRunId, RunnerStopReport>>>,
    #[cfg(feature = "test-support")]
    resume_before_transition: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    resume_after_transition: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    submit_after_admission: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    terminal_before_session: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    read_after_selection: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    output_before_finish: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    output_after_diagnostic: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    idle_wake_after_resume: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    idle_wake_before_resume: Option<Arc<AsyncMutex<Option<Arc<RunGate>>>>>,
    #[cfg(feature = "test-support")]
    idle_wake_duplicate: Option<Arc<Notify>>,
    #[cfg(feature = "test-support")]
    terminal_transition_failures: Arc<AtomicUsize>,
    #[cfg(feature = "test-support")]
    terminal_settlement_failures: Arc<AtomicUsize>,
    #[cfg(feature = "test-support")]
    account_completion_failure: Arc<AtomicBool>,
    #[cfg(feature = "test-support")]
    account_completion_failure_run: Option<(AgentRunId, Arc<AtomicBool>)>,
    #[cfg(feature = "test-support")]
    before_limit_pool: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    fallback_after_account_acquire: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    before_store_admission: Option<Arc<AsyncMutex<Option<Arc<RunGate>>>>>,
    #[cfg(feature = "test-support")]
    before_launch: Option<Arc<AsyncMutex<Option<Arc<RunGate>>>>>,
    #[cfg(feature = "test-support")]
    fail_before_launch: bool,
    #[cfg(feature = "test-support")]
    before_inbox_observe: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    before_inbox_stop: Option<Arc<AsyncMutex<Option<Arc<RunGate>>>>>,
    #[cfg(feature = "test-support")]
    before_queued_cancel_transition: Option<Arc<RunGate>>,
    #[cfg(feature = "test-support")]
    state_notify: Arc<Notify>,
    #[cfg(feature = "test-support")]
    author_settlement_waits: tokio::sync::watch::Sender<Vec<AgentRunId>>,
    #[cfg(feature = "test-support")]
    control_requests: tokio::sync::watch::Sender<Vec<AgentRunId>>,
    #[cfg(feature = "test-support")]
    author_transition_count: Arc<AtomicUsize>,
    #[cfg(feature = "test-support")]
    after_author_transition: Option<(usize, Arc<RunGate>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReconcileScope {
    All,
    Blocked,
}

impl RunServices {
    fn current_launch(&self) -> Result<RunLaunchConfig> {
        let launch = if self.reload_launch_from_store {
            RunLaunchConfig::from_store_and_host_environment(self.store.as_ref())?
        } else {
            self.launch.lock().map(|launch| launch.clone()).map_err(|_| persistence())?
        };
        let backend = self.backend.borrow();
        if backend.micro_vm_refusal.is_none()
            && backend.runner_for(IsolationClass::MicroVm).is_some()
        {
            Ok(launch.with_installed_guest_image())
        } else {
            Ok(launch)
        }
    }

    pub fn with_live_launch_config(mut self) -> Self {
        self.reload_launch_from_store = true;
        self
    }

    pub fn set_local_task_launch_override(
        &self,
        profile: Option<store::LocalTaskLaunchOverride>,
    ) -> Result<()> {
        let mut launch = self.launch.lock().map_err(|_| persistence())?;
        *launch =
            crate::agent_run_launch::set_local_task_launch_override(self.store.as_ref(), profile)?;
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn resolved_guest_run_launch(&self, cli: AgentCli) -> Result<agents::GuestRunLaunch> {
        self.current_launch()?.resolve_guest_run(cli)
    }

    pub fn conflict_available(&self) -> Result<bool> {
        Ok(self.conflict_model_family()?.is_some())
    }

    pub fn conflict_model_family(&self) -> Result<Option<String>> {
        self.refresh_micro_vm()?;
        let account_pool_available = self.current_account_pool()?.is_some();
        if !(self.reconciled.load(Ordering::Acquire)
            && self.history_root.is_some()
            && self.runner_configured()
            && self.runner().isolation() == IsolationClass::MicroVm
            && account_pool_available
            && self.account_lanes_configured())
        {
            return Ok(None);
        }
        let cli = self.cli_for_run(RunKind::Conflict, None)?;
        match self
            .current_launch()?
            .resolve_guest_run(cli)
            .and_then(|_| self.validate_micro_vm_model(cli, None))
        {
            Ok(_) => {}
            Err(Error::MicroVmRefused { .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
        Ok(Some(self.current_launch()?.resolve_guest_run(cli)?.profile.program))
    }

    pub fn new_isolated(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
    ) -> Result<Self> {
        let mut services = Self::new(scope, store, scheduler, leases, capacity, launch)?;
        services.install_unavailable_runner();
        Ok(services)
    }

    pub fn new_isolated_no_accounts(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
    ) -> Result<Self> {
        let mut services =
            Self::new_inner(scope, store, scheduler, leases, capacity, launch, false)?;
        services.install_unavailable_runner();
        Ok(services.with_no_accounts())
    }

    fn install_unavailable_runner(&mut self) {
        #[cfg(feature = "test-support")]
        if std::env::var(TEST_DIRECT_RUNNER_ENVIRONMENT)
            .is_ok_and(|value| value == TEST_DIRECT_RUNNER_ENABLED)
        {
            return;
        }
        let runner: Arc<dyn AgentRunner> = Arc::new(UnavailableRunner);
        self.backend.send_modify(|backend| backend.replace_runner(&self.store, runner, false));
    }

    pub fn new(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
    ) -> Result<Self> {
        Self::new_inner(scope, store, scheduler, leases, capacity, launch, true)
    }

    fn new_inner(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
        load_existing_pool: bool,
    ) -> Result<Self> {
        #[cfg(not(feature = "test-support"))]
        let runner: Arc<dyn AgentRunner> = Arc::new(UnavailableRunner);
        #[cfg(feature = "test-support")]
        let runner: Arc<dyn AgentRunner> =
            Arc::new(agents::DirectProcessRunner::new(Arc::clone(&leases), Arc::clone(&store)));
        if capacity == 0 {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunCapacityZero));
        }
        let account_pool = if load_existing_pool {
            agents::AccountPool::load_existing(
                Arc::clone(&store),
                Arc::new(agents::SystemAccountPoolClock),
            )?
            .map(Arc::new)
        } else {
            None
        };
        let backend = IsolationBackend::new(&store, runner, cfg!(feature = "test-support"));
        let injected_credentials = InjectedCredentials::observing(&store)?;
        Ok(Self {
            scope,
            reconciliation_repository: None,
            store,
            scheduler,
            leases,
            capacity,
            account_pool,
            lane_dispatcher: None,
            lane_profile_root: None,
            durable_account_pool: load_existing_pool,
            require_account_pool: false,
            pool_family: None,
            pool_wait_for_cooling: true,
            admission: Arc::new(Mutex::new(())),
            reconciled: Arc::new(AtomicBool::new(false)),
            reconcile_lock: Arc::new(AsyncMutex::new(())),
            dispatch_lock: Arc::new(AsyncMutex::new(())),
            queue_worker_started: Arc::new(AtomicBool::new(false)),
            queue_notify: Arc::new(Notify::new()),
            settlement_notify: Arc::new(Notify::new()),
            queue_lifetime: Arc::new(()),
            command_run_ids: None,
            launch: Arc::new(Mutex::new(launch)),
            reload_launch_from_store: false,
            backend: Arc::new(watch::channel(backend).0),
            micro_vm_redetector: None,
            redetect_lock: Arc::new(Mutex::new(())),
            mcp_host: None,
            injected_credentials,
            bus: None,
            live: Arc::new(AsyncMutex::new(HashMap::new())),
            abandoned_authors: Arc::new(AsyncMutex::new(HashSet::new())),
            terminal_recovery: Arc::new(AsyncMutex::new(HashMap::new())),
            terminal_recovery_errors: Arc::new(AsyncMutex::new(HashSet::new())),
            microvm_recovery_errors: Arc::new(AsyncMutex::new(HashMap::new())),
            recovery_completion_errors: Arc::new(AsyncMutex::new(HashMap::new())),
            pending_terminal_settlements: Arc::new(AsyncMutex::new(HashSet::new())),
            pending_recovery_proofs: Arc::new(AsyncMutex::new(HashMap::new())),
            outputs: Arc::new(AsyncMutex::new(HashMap::new())),
            retained_outputs: Arc::new(AsyncMutex::new(HashMap::new())),
            idle_wakes: Arc::new(AsyncMutex::new(HashSet::new())),
            dispatch_backoff: Arc::new(AsyncMutex::new(DispatchBackoff::default())),
            history_root: None,
            #[cfg(feature = "test-support")]
            environment_plan_override: None,
            granted_only: false,
            paused_proofs: Arc::new(AsyncMutex::new(HashMap::new())),
            #[cfg(feature = "test-support")]
            resume_before_transition: None,
            #[cfg(feature = "test-support")]
            resume_after_transition: None,
            #[cfg(feature = "test-support")]
            submit_after_admission: None,
            #[cfg(feature = "test-support")]
            terminal_before_session: None,
            #[cfg(feature = "test-support")]
            read_after_selection: None,
            #[cfg(feature = "test-support")]
            output_before_finish: None,
            #[cfg(feature = "test-support")]
            output_after_diagnostic: None,
            #[cfg(feature = "test-support")]
            idle_wake_after_resume: None,
            #[cfg(feature = "test-support")]
            idle_wake_before_resume: None,
            #[cfg(feature = "test-support")]
            idle_wake_duplicate: None,
            #[cfg(feature = "test-support")]
            terminal_transition_failures: Arc::new(AtomicUsize::new(0)),
            #[cfg(feature = "test-support")]
            terminal_settlement_failures: Arc::new(AtomicUsize::new(0)),
            #[cfg(feature = "test-support")]
            account_completion_failure: Arc::new(AtomicBool::new(false)),
            #[cfg(feature = "test-support")]
            account_completion_failure_run: None,
            #[cfg(feature = "test-support")]
            before_limit_pool: None,
            #[cfg(feature = "test-support")]
            fallback_after_account_acquire: None,
            #[cfg(feature = "test-support")]
            before_store_admission: None,
            #[cfg(feature = "test-support")]
            before_launch: None,
            #[cfg(feature = "test-support")]
            fail_before_launch: false,
            #[cfg(feature = "test-support")]
            before_inbox_observe: None,
            #[cfg(feature = "test-support")]
            before_inbox_stop: None,
            #[cfg(feature = "test-support")]
            before_queued_cancel_transition: None,
            #[cfg(feature = "test-support")]
            state_notify: Arc::new(Notify::new()),
            #[cfg(feature = "test-support")]
            author_settlement_waits: tokio::sync::watch::channel(Vec::new()).0,
            #[cfg(feature = "test-support")]
            control_requests: tokio::sync::watch::channel(Vec::new()).0,
            #[cfg(feature = "test-support")]
            author_transition_count: Arc::new(AtomicUsize::new(0)),
            #[cfg(feature = "test-support")]
            after_author_transition: None,
        })
    }

    #[cfg(feature = "test-support")]
    pub fn with_runner_for_test(mut self, runner: Arc<dyn AgentRunner>) -> Self {
        self.backend.send_modify(|backend| backend.replace_runner(&self.store, runner, true));
        if self.account_pool.is_none() && self.lane_profile_root.is_none() {
            self.durable_account_pool = false;
        }
        self
    }

    #[cfg(feature = "test-support")]
    pub fn attach_micro_vm_runner_for_test(&self, runner: Arc<dyn AgentRunner>) {
        self.backend
            .send_modify(|backend| backend.attach_micro_vm_runner_for_test(&self.store, runner));
    }

    #[cfg(feature = "test-support")]
    pub fn with_launch_for_test(mut self, launch: RunLaunchConfig) -> Self {
        self.launch = Arc::new(Mutex::new(launch));
        self.reload_launch_from_store = false;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_terminal_transition_failures_for_test(
        mut self,
        failures: Arc<AtomicUsize>,
    ) -> Self {
        self.terminal_transition_failures = failures;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_terminal_settlement_failures_for_test(
        mut self,
        failures: Arc<AtomicUsize>,
    ) -> Self {
        self.terminal_settlement_failures = failures;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_account_completion_failure_for_test(mut self, failure: Arc<AtomicBool>) -> Self {
        self.account_completion_failure = failure;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_account_completion_failure_for_run_test(
        mut self,
        run_id: AgentRunId,
        enabled: Arc<AtomicBool>,
    ) -> Self {
        self.account_completion_failure_run = Some((run_id, enabled));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_limit_pool_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_limit_pool = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_fallback_after_account_acquire_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.fallback_after_account_acquire = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_store_admission_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_store_admission = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_launch_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_launch = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_fail_before_launch_for_test(mut self) -> Self {
        self.fail_before_launch = true;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_inbox_observe_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_inbox_observe = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_inbox_stop_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_inbox_stop = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_queued_cancel_transition_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_queued_cancel_transition = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn state_notifications_for_test(&self) -> Arc<Notify> {
        Arc::clone(&self.state_notify)
    }

    #[cfg(feature = "test-support")]
    pub fn author_settlement_waits_for_test(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<AgentRunId>> {
        self.author_settlement_waits.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub fn control_requests_for_test(&self) -> tokio::sync::watch::Receiver<Vec<AgentRunId>> {
        self.control_requests.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub fn with_after_author_transition_for_test(
        mut self,
        ordinal: usize,
        gate: Arc<RunGate>,
    ) -> Self {
        self.after_author_transition = Some((ordinal, gate));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn reset_reconciliation_for_test(&self) {
        self.reconciled.store(false, Ordering::Release);
    }

    #[cfg(feature = "test-support")]
    pub async fn terminal_recovery_pending_for_test(&self, run_id: AgentRunId) -> bool {
        self.terminal_recovery.lock().await.contains_key(&run_id)
    }

    #[cfg(feature = "test-support")]
    pub async fn forget_output_slot_for_test(&self, run_id: AgentRunId) {
        self.outputs.lock().await.remove(&run_id);
    }

    #[cfg(feature = "test-support")]
    pub fn run_lease_fence_for_test(&self, record: &AgentRunRecord) -> Result<Option<u64>> {
        let repository = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let repository_path = repository.to_str().ok_or_else(persistence)?;
        let worktree_path = agent_worktree_path(repository_path, record.run.run_id)?;
        let admission = Arc::new(self.scope.admit(&repository)?);
        let backend = RepositoryLocalLeaseBackend::for_run_worktree(
            Arc::clone(&self.scope),
            admission.clone(),
            &worktree_path,
        )?;
        backend
            .current_record()
            .map(|record| record.map(|record| record.fence().get()))
            .map_err(|error| map_lease_error(&admission, error))
    }

    async fn terminal_transition(
        &self,
        current: &AgentRunRecord,
        transition: RunTransition,
    ) -> Result<AgentRun> {
        self.terminal_transition_with_artifacts(current, transition, None).await
    }

    async fn terminal_transition_with_artifacts(
        &self,
        current: &AgentRunRecord,
        transition: RunTransition,
        artifacts: Option<(PathBuf, Vec<AgentArtifactWriteInput>)>,
    ) -> Result<AgentRun> {
        #[cfg(feature = "test-support")]
        if self
            .terminal_transition_failures
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| count.checked_sub(1))
            .is_ok()
        {
            return Err(persistence());
        }
        let run = match artifacts {
            Some((root, inputs)) => {
                let now = now_ms()?.max(current.run.updated_at_ms);
                let (next, step) = apply_run_transition(current, &transition, now)?;
                self.store
                    .write_agent_failure_artifacts_with_transition(
                        &root,
                        current.run.run_id,
                        current.run.revision,
                        next.clone(),
                        step,
                        inputs,
                    )
                    .await?;
                next.run
            }
            None => transition_record_async(self.store.as_ref(), current, transition).await?,
        };
        self.settlement_notify.notify_waiters();
        #[cfg(feature = "test-support")]
        self.state_notify.notify_waiters();
        Ok(run)
    }

    async fn terminal_failure_transition(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
        failure: RunFailure,
    ) -> Result<AgentRun> {
        let mut persisted_digests = HashMap::new();
        if current.run.state == RunState::RecoveryBlocked
            && entry.output_slot.artifact_root.is_some()
        {
            let mut cursor = None;
            loop {
                let detail = self
                    .store
                    .get_agent_run_detail(current.run.run_id, None, cursor, AGENT_RUN_PAGE_LIMIT)
                    .await?;
                persisted_digests.extend(
                    detail
                        .artifacts
                        .into_iter()
                        .map(|artifact| (artifact.kind, artifact.sha256_hex)),
                );
                match detail.next_artifact_id {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
        }
        let (failure, artifacts) = validated_failure_artifacts(
            &entry.output_slot,
            entry.handle.as_ref(),
            current.run.run_id,
            &persisted_digests,
            failure,
        )
        .await?;
        let run = self
            .terminal_transition_with_artifacts(
                current,
                RunTransition::Failed(failure.clone()),
                artifacts,
            )
            .await?;
        if let RunFailure::OutputInvalid { cause } = failure {
            eprintln!("agent run {} output invalid: {cause}", current.run.run_id);
        }
        Ok(run)
    }

    async fn retry_terminal_failure_transition(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
        failure: RunFailure,
    ) -> Result<AgentRun> {
        for attempt in 0..TERMINAL_TRANSITION_RETRIES {
            match self.terminal_failure_transition(current, entry, failure.clone()).await {
                Ok(run) => return Ok(run),
                Err(error) if attempt + 1 == TERMINAL_TRANSITION_RETRIES => return Err(error),
                Err(error) => {
                    eprintln!("agent run terminal transition retry: {error}");
                    tokio::time::sleep(TERMINAL_TRANSITION_BACKOFF).await;
                }
            }
        }
        Err(persistence())
    }

    async fn retry_terminal_transition(
        &self,
        current: &AgentRunRecord,
        transition: RunTransition,
    ) -> Result<AgentRun> {
        for attempt in 0..TERMINAL_TRANSITION_RETRIES {
            match self.terminal_transition(current, transition.clone()).await {
                Ok(run) => return Ok(run),
                Err(error) if attempt + 1 == TERMINAL_TRANSITION_RETRIES => return Err(error),
                Err(error) => {
                    eprintln!("agent run terminal transition retry: {error}");
                    tokio::time::sleep(TERMINAL_TRANSITION_BACKOFF).await;
                }
            }
        }
        Err(persistence())
    }

    async fn stop_terminal_guest(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
    ) -> Result<Option<RunnerStopReport>> {
        if entry.handle.isolation() != IsolationClass::MicroVm {
            return Ok(None);
        }
        let stop = entry
            .lifecycle
            .stop(
                current.run.run_id,
                current.run.revision,
                entry.permit.as_ref(),
                entry.handle.as_ref(),
            )
            .await?;
        if !stop.confirmed() {
            return Err(run_error(AgentRunError::StopUnconfirmed {
                run_id: current.run.run_id.to_hex(),
            }));
        }
        Ok(Some(stop))
    }

    async fn settle_terminal(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
        now: i64,
    ) -> Result<AgentRunRecord> {
        #[cfg(feature = "test-support")]
        if self
            .terminal_settlement_failures
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| count.checked_sub(1))
            .is_ok()
        {
            return Err(persistence());
        }
        let stop = self.stop_terminal_guest(current, entry).await?;
        let invalid_cause = {
            let output = entry.output_slot.value.lock().await;
            match output.as_ref() {
                Some(Err(Error::AgentRun {
                    reason: AgentRunError::OutputInvalid { cause, .. },
                })) => Some(cause.clone()),
                _ => None,
            }
        };
        let artifacts = if invalid_cause.is_none()
            && matches!(
                stop.as_ref().map(RunnerStopReport::verdict),
                Some(RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                    code: SUCCESS_GUEST_EXIT_CODE
                })))
            ) {
            None
        } else {
            match failure_artifacts(
                &entry.output_slot,
                entry.handle.as_ref(),
                current.run.run_id,
                &HashMap::new(),
            )
            .await
            {
                Ok(artifacts) => artifacts,
                Err(Error::AgentRun { reason: AgentRunError::OutputInvalid { cause, .. } }) => {
                    let cause = match invalid_cause {
                        Some(first) => first,
                        None => cause,
                    };
                    return self.settle_output_invalid(current, cause, None).await;
                }
                Err(error) => return Err(error),
            }
        };
        if let Some(cause) = invalid_cause {
            return self.settle_output_invalid(current, cause, artifacts).await;
        }
        entry
            .lifecycle
            .settle_with_failure_artifacts(
                current.run.run_id,
                current.run.revision,
                entry.permit.as_ref(),
                entry.handle.as_ref(),
                now,
                artifacts,
            )
            .await
    }

    async fn settle_output_invalid(
        &self,
        current: &AgentRunRecord,
        cause: Box<AgentRunOutputInvalidCause>,
        artifacts: Option<(PathBuf, Vec<AgentArtifactWriteInput>)>,
    ) -> Result<AgentRunRecord> {
        self.terminal_transition_with_artifacts(
            current,
            RunTransition::Failed(RunFailure::OutputInvalid { cause: cause.clone() }),
            artifacts,
        )
        .await?;
        eprintln!("agent run {} output invalid: {cause}", current.run.run_id);
        self.store.get_agent_run(current.run.run_id).await
    }

    async fn fail_running_inbox_delivery(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
        mut failure: RunFailure,
    ) -> Result<AgentRunRecord> {
        let intent = if current.run.state == RunState::RecoveryBlocked {
            if current.run.failure.as_ref() != Some(&failure) {
                match current.run.failure.as_ref() {
                    Some(
                        recorded @ (RunFailure::OutputInvalid { .. }
                        | RunFailure::RunnerHostRejected { .. }),
                    ) => {
                        failure = recorded.clone();
                    }
                    _ => return Err(persistence()),
                }
            }
            current.clone()
        } else {
            for attempt in 0..TERMINAL_TRANSITION_RETRIES {
                let (validated_failure, artifacts) = validated_failure_artifacts(
                    &entry.output_slot,
                    entry.handle.as_ref(),
                    current.run.run_id,
                    &HashMap::new(),
                    failure,
                )
                .await?;
                failure = validated_failure;
                match self
                    .terminal_transition_with_artifacts(
                        current,
                        RunTransition::RecoveryBlocked(failure.clone()),
                        artifacts,
                    )
                    .await
                {
                    Ok(_) => {
                        eprintln!("agent inbox terminal recovery pending: {failure:?}");
                        break;
                    }
                    Err(error) if attempt + 1 == TERMINAL_TRANSITION_RETRIES => return Err(error),
                    Err(error) => {
                        eprintln!("agent run recovery transition retry: {error}");
                        tokio::time::sleep(TERMINAL_TRANSITION_BACKOFF).await;
                    }
                }
            }
            self.store.get_agent_run(current.run.run_id).await?
        };
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.before_inbox_stop
            && let Some(gate) = gate.lock().await.take()
        {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        entry.output_slot.pending_inbox_failure_stop.store(true, Ordering::Release);
        let stop = entry
            .lifecycle
            .stop(
                intent.run.run_id,
                intent.run.revision,
                entry.permit.as_ref(),
                entry.handle.as_ref(),
            )
            .await?;
        if !stop.confirmed() {
            entry
                .lifecycle
                .recover_unconfirmed_stop(&intent, entry.handle.as_ref())
                .await?
                .ok_or_else(|| {
                    run_error(AgentRunError::StopUnconfirmed { run_id: intent.run.run_id.to_hex() })
                })?;
        }
        entry.output_slot.stop_output.store(true, Ordering::Release);
        entry.output_slot.stop_output_notify.notify_waiters();
        tokio::time::timeout(INBOX_OUTPUT_SETTLEMENT_TIMEOUT, async {
            loop {
                let notified = entry.output_slot.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if entry.output_slot.finished.load(Ordering::Acquire) {
                    break;
                }
                notified.await;
            }
        })
        .await
        .map_err(|_| {
            run_error(AgentRunError::OutputTerminalMissing { run_id: intent.run.run_id.to_hex() })
        })?;
        let failure = if matches!(
            failure,
            RunFailure::InboxRelayExited { .. }
                | RunFailure::InboxRelayUnavailable
                | RunFailure::OutputInvalid { .. }
        ) {
            match entry.handle.inspect_micro_vm().await? {
                RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::HostRejected {
                    cause,
                })) => RunFailure::RunnerHostRejected { cause },
                _ => failure,
            }
        } else {
            failure
        };
        self.retry_terminal_failure_transition(&intent, entry, failure).await?;
        self.store.get_agent_run(intent.run.run_id).await
    }

    fn complete_account_lease(&self, lease: &mut AccountLeaseGuard) -> Result<()> {
        #[cfg(feature = "test-support")]
        let targeted_failure = if let Some((run_id, enabled)) = &self.account_completion_failure_run
        {
            enabled.load(Ordering::Acquire) && lease.lease()?.run_id == *run_id
        } else {
            false
        };
        #[cfg(feature = "test-support")]
        if self.account_completion_failure.load(Ordering::Acquire) || targeted_failure {
            return Err(persistence());
        }
        lease.complete()
    }

    async fn reconcile_terminal_recovery(&self) -> Result<()> {
        let mut pending = self
            .terminal_recovery
            .lock()
            .await
            .iter()
            .map(|(run_id, failure)| (*run_id, failure.clone()))
            .collect::<Vec<_>>();
        pending.sort_unstable_by_key(|(run_id, _)| *run_id);
        let mut first_error = None;
        for (run_id, failure) in pending {
            let mut entries = self.live.lock().await;
            let current = match self.store.get_agent_run(run_id).await {
                Ok(current) => current,
                Err(error) => {
                    eprintln!("agent run terminal recovery read failed: {error}");
                    continue;
                }
            };
            if current.run.state == RunState::Running
                && self.pending_terminal_settlements.lock().await.contains(&run_id)
            {
                let Some(entry) = entries.get_mut(&run_id) else {
                    continue;
                };
                let now = match now_ms() {
                    Ok(now) => now.max(current.run.updated_at_ms),
                    Err(error) => {
                        eprintln!("agent run terminal settlement clock failed: {error}");
                        continue;
                    }
                };
                match self.settle_terminal(&current, entry, now).await {
                    Ok(settled) => {
                        if !matches!(
                            settled.run.state,
                            RunState::Completed | RunState::Failed | RunState::Cancelled
                        ) {
                            eprintln!(
                                "agent run terminal settlement retry retained {:?}",
                                settled.run.state
                            );
                            continue;
                        }
                        if let Some(lease) = entry.account_lease.as_mut()
                            && let Err(error) = self.complete_account_lease(lease)
                        {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                            continue;
                        }
                        entry.account_lease = None;
                        self.pending_terminal_settlements.lock().await.remove(&run_id);
                        self.queue_notify.notify_one();
                    }
                    Err(error) => eprintln!("agent run terminal settlement retry failed: {error}"),
                }
                continue;
            }
            if let Some(
                failure @ (RunFailure::InboxDeliveryFailed
                | RunFailure::InboxRelayUnavailable
                | RunFailure::InboxRelayExited { .. }
                | RunFailure::AgentCliExited { .. }
                | RunFailure::RunnerLost
                | RunFailure::RunnerStageFailed { .. }
                | RunFailure::RunnerHostRejected { .. }
                | RunFailure::RunnerExitCode { .. }
                | RunFailure::RunnerFailed
                | RunFailure::OutputInvalid { .. }
                | RunFailure::EgressSocketStalled
                | RunFailure::InboxProtocolRejected),
            ) = current.run.failure.as_ref()
                && current.run.state == RunState::RecoveryBlocked
            {
                let Some(entry) = entries.get_mut(&run_id) else {
                    continue;
                };
                match self.fail_running_inbox_delivery(&current, entry, failure.clone()).await {
                    Ok(_) => self.queue_notify.notify_one(),
                    Err(error) => self.log_inbox_recovery_error_once(run_id, &error).await,
                }
                continue;
            }
            if current.run.state != RunState::Running {
                self.pending_terminal_settlements.lock().await.remove(&run_id);
                if let Some(entry) = entries.get_mut(&run_id)
                    && matches!(
                        current.run.state,
                        RunState::Completed | RunState::Failed | RunState::Cancelled
                    )
                {
                    if let Some(lease) = entry.account_lease.as_mut()
                        && let Err(error) = self.complete_account_lease(lease)
                    {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                        continue;
                    }
                    entry.account_lease = None;
                    if let Err(error) =
                        cleanup_live(entry.lifecycle.as_ref(), entry, &current).await
                    {
                        eprintln!("agent run terminal recovery cleanup failed: {error}");
                        continue;
                    }
                }
                if current.run.kind == RunKind::Author
                    && let Err(error) = self.cleanup_abandoned_author(run_id).await
                {
                    eprintln!("abandoned author cleanup failed: {error}");
                    continue;
                }
                entries.remove(&run_id);
                self.outputs.lock().await.remove(&run_id);
                self.terminal_recovery.lock().await.remove(&run_id);
                self.terminal_recovery_errors.lock().await.remove(&run_id);
                self.settlement_notify.notify_waiters();
                #[cfg(feature = "test-support")]
                self.state_notify.notify_waiters();
                self.queue_notify.notify_one();
                continue;
            }
            if matches!(
                &failure,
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
            ) {
                let Some(entry) = entries.get_mut(&run_id) else {
                    continue;
                };
                match self.fail_running_inbox_delivery(&current, entry, failure).await {
                    Ok(_) => self.queue_notify.notify_one(),
                    Err(error) => self.log_inbox_recovery_error_once(run_id, &error).await,
                }
                continue;
            }
            match retire_limit_error(self, &mut entries, &current, failure).await {
                Ok(()) => {
                    self.terminal_recovery.lock().await.remove(&run_id);
                    self.terminal_recovery_errors.lock().await.remove(&run_id);
                    self.queue_notify.notify_one();
                }
                Err(error) => eprintln!("agent run terminal recovery failed: {error}"),
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    async fn log_inbox_recovery_error_once(&self, run_id: AgentRunId, error: &Error) {
        if self.terminal_recovery_errors.lock().await.insert(run_id) {
            eprintln!("agent inbox terminal recovery failed: {error}");
        }
    }

    async fn hand_off_terminal_recovery(&self, run_id: AgentRunId, failure: RunFailure) {
        let mut pending = self.terminal_recovery.lock().await;
        match pending.entry(run_id) {
            Entry::Vacant(entry) => {
                entry.insert(failure);
            }
            Entry::Occupied(mut entry) if failure != RunFailure::Persistence => {
                entry.insert(failure);
            }
            Entry::Occupied(_) => {}
        }
        drop(pending);
        self.settlement_notify.notify_waiters();
        self.queue_notify.notify_one();
    }

    async fn retry_pending_recovery_proofs(&self) {
        let pending = self.pending_recovery_proofs.lock().await.clone();
        for (run_id, pending_proof) in pending {
            match pending_proof.runner.complete_recovery(pending_proof.proof).await {
                Ok(()) => {
                    self.pending_recovery_proofs.lock().await.remove(&run_id);
                    self.recovery_completion_errors.lock().await.remove(&run_id);
                }
                Err(error) => self.log_recovery_completion_error_once(run_id, &error).await,
            }
        }
    }

    async fn record_recovery_completion_error(&self, run_id: AgentRunId, error: &Error) -> bool {
        record_recovery_error_cause_once(&self.recovery_completion_errors, run_id, error).await
    }

    async fn log_recovery_completion_error_once(&self, run_id: AgentRunId, error: &Error) {
        if self.record_recovery_completion_error(run_id, error).await {
            eprintln!("agent run recovery completion unavailable: {error}");
        }
    }

    #[cfg(feature = "test-support")]
    pub async fn record_recovery_completion_error_for_test(
        &self,
        run_id: AgentRunId,
        error: &Error,
    ) -> bool {
        self.record_recovery_completion_error(run_id, error).await
    }

    async fn retry_terminal_direct_recoveries(&self) -> Result<bool> {
        let direct: Arc<dyn AgentRunner> = Arc::new(agents::DirectProcessRunner::new(
            Arc::clone(&self.leases),
            Arc::clone(&self.store),
        ));
        let mut cursor = None;
        let mut pending = false;
        loop {
            let rows = self
                .store
                .list_terminal_direct_process_identities(cursor, AGENT_RUN_PAGE_LIMIT)
                .await?;
            let has_more = rows.len() == AGENT_RUN_PAGE_LIMIT as usize;
            for (run_id, attempt, value) in rows {
                cursor = Some(run_id);
                let record = self.store.get_agent_run(run_id).await?;
                let runner = match record.run.required_isolation {
                    IsolationClass::OsSandbox => {
                        self.backend.borrow().runner_for(IsolationClass::OsSandbox)
                    }
                    IsolationClass::DirectProcess => {
                        match self.backend.borrow().runner_for(IsolationClass::DirectProcess) {
                            Some(runner) => Some(runner),
                            None => Some(Arc::clone(&direct)),
                        }
                    }
                    IsolationClass::MicroVm => return Err(persistence()),
                };
                let Some(runner) = runner else {
                    pending = true;
                    continue;
                };
                let fence = match RepositoryLeaseFence::new(value) {
                    Ok(fence) => fence,
                    Err(error) => {
                        eprintln!("agent run direct recovery fence invalid: {error}");
                        pending = true;
                        continue;
                    }
                };
                match runner.recover_lost(run_id, attempt, fence).await {
                    Ok(Some(proof)) if proof.matches_attempt(run_id, attempt, fence) => {
                        if let Err(error) = runner.complete_recovery(proof).await {
                            self.log_recovery_completion_error_once(run_id, &error).await;
                            pending = true;
                        } else {
                            self.recovery_completion_errors.lock().await.remove(&run_id);
                        }
                    }
                    Ok(_) => pending = true,
                    Err(error) => {
                        eprintln!("agent run direct recovery proof unavailable: {error}");
                        pending = true;
                    }
                }
            }
            if !has_more {
                return Ok(pending);
            }
        }
    }

    async fn retry_unsettled_microvm_recoveries(&self) -> Result<bool> {
        let Some(runner) = self.backend.borrow().runner_for(IsolationClass::MicroVm) else {
            return Ok(false);
        };
        let records = self.store.list_unsettled_microvms().await?;
        let mut attempted = HashSet::new();
        let mut pending = false;
        for record in records {
            if record.session.state != MicroVmState::Stopping {
                continue;
            }
            let run = match self.store.get_agent_run(record.session.run_id).await {
                Ok(run) => run,
                Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => continue,
                Err(error) => return Err(error),
            };
            if !matches!(
                run.run.state,
                RunState::Completed | RunState::Failed | RunState::Cancelled
            ) || run.run.required_isolation != IsolationClass::MicroVm
                || !attempted.insert(record.session.run_id)
            {
                continue;
            }
            let fence = match RepositoryLeaseFence::new(record.run_fence) {
                Ok(fence) => fence,
                Err(error) => {
                    eprintln!("agent run recovery fence invalid: {error}");
                    continue;
                }
            };
            match runner.recover_lost(run.run.run_id, run.run.attempt, fence).await {
                Ok(Some(proof))
                    if proof.matches_attempt(run.run.run_id, run.run.attempt, fence) =>
                {
                    if let Err(error) = runner.complete_recovery(proof).await {
                        self.log_microvm_recovery_error_once(run.run.run_id, &error).await;
                        pending = true;
                    } else {
                        self.microvm_recovery_errors.lock().await.remove(&run.run.run_id);
                    }
                }
                Ok(_) => pending = true,
                Err(error) => {
                    self.log_microvm_recovery_error_once(run.run.run_id, &error).await;
                    pending = true;
                }
            }
        }
        Ok(pending)
    }

    async fn log_microvm_recovery_error_once(&self, run_id: AgentRunId, error: &Error) {
        if record_recovery_error_cause_once(&self.microvm_recovery_errors, run_id, error).await {
            eprintln!("agent run recovery proof unavailable: {error}");
        }
    }

    #[cfg(feature = "test-support")]
    pub fn with_resume_gates_for_test(
        mut self,
        before: Option<Arc<RunGate>>,
        after: Option<Arc<RunGate>>,
    ) -> Self {
        self.resume_before_transition = before;
        self.resume_after_transition = after;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_submit_gate_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.submit_after_admission = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_output_gates_for_test(
        mut self,
        terminal: Option<Arc<RunGate>>,
        read: Option<Arc<RunGate>>,
    ) -> Self {
        self.terminal_before_session = terminal;
        self.read_after_selection = read;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_output_before_finish_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.output_before_finish = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_output_after_diagnostic_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.output_after_diagnostic = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_idle_wake_gates_for_test(
        mut self,
        after_resume: Arc<RunGate>,
        duplicate: Arc<Notify>,
    ) -> Self {
        self.idle_wake_after_resume = Some(after_resume);
        self.idle_wake_duplicate = Some(duplicate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_idle_wake_before_resume_for_test(
        mut self,
        gate: Arc<RunGate>,
        duplicate: Arc<Notify>,
    ) -> Self {
        self.idle_wake_before_resume = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self.idle_wake_duplicate = Some(duplicate);
        self
    }

    pub fn with_micro_vm_runner(
        self,
        runner: Arc<agents::microvm::session::MicroVmRunner>,
    ) -> Self {
        self.backend.send_modify(|backend| backend.attach_micro_vm(&self.store, runner));
        self
    }

    pub fn with_micro_vm_redetector(mut self, redetector: Arc<MicroVmRedetector>) -> Self {
        self.micro_vm_redetector = Some(redetector);
        self
    }

    pub fn with_os_sandbox_runner(self) -> Result<Self> {
        let runner: Arc<dyn AgentRunner> = Arc::new(agents::DirectProcessRunner::os_sandbox(
            Arc::clone(&self.leases),
            Arc::clone(&self.store),
        )?);
        self.backend.send_modify(|backend| backend.replace_runner(&self.store, runner, true));
        Ok(self)
    }

    #[cfg(feature = "test-support")]
    pub fn with_environment_plan_for_test(
        mut self,
        plan: AgentEnvironmentPlan,
        data_dir: PathBuf,
    ) -> Self {
        self.environment_plan_override = Some((plan, data_dir));
        self
    }

    pub fn with_mcp_host(mut self, host: Arc<dyn RunMcpHost>) -> Self {
        self.mcp_host = Some(host);
        self
    }

    pub fn injected_credentials(&self) -> InjectedCredentials {
        self.injected_credentials.clone()
    }

    pub fn with_owned_command_runs(mut self) -> Self {
        self.command_run_ids = Some(Arc::new(Mutex::new(HashSet::new())));
        self
    }

    fn permits_run(&self, run_id: AgentRunId) -> Result<bool> {
        match &self.command_run_ids {
            Some(ids) => Ok(ids.lock().map_err(|_| persistence())?.contains(&run_id)),
            None => Ok(true),
        }
    }

    pub fn with_bus(mut self, bus: BusService) -> Self {
        self.bus = Some(bus);
        self
    }

    pub fn bus(&self) -> Option<&BusService> {
        self.bus.as_ref()
    }

    fn spawn_idle_wake(&self, run_id: AgentRunId) {
        let Some(bus) = self.bus.clone() else {
            return;
        };
        let services = self.clone();
        tokio::spawn(async move {
            if !services.idle_wakes.lock().await.insert(run_id) {
                #[cfg(feature = "test-support")]
                if let Some(duplicate) = &services.idle_wake_duplicate {
                    duplicate.notify_one();
                }
                return;
            }
            let result = services.wait_for_idle_wake(&bus, run_id).await;
            services.idle_wakes.lock().await.remove(&run_id);
            if let Err(error) = result {
                eprintln!("agent inbox wake unavailable: {error}");
            }
        });
    }

    async fn wait_for_idle_wake(&self, bus: &BusService, run_id: AgentRunId) -> Result<()> {
        let recipient = BusPrincipalId(run_id.to_hex());
        let (subscription, mut changes, mut stopped) =
            bus.subscribe_recipient(recipient.clone(), INBOX_START_SEQUENCE)?;
        let result = async {
            let mut lease_conflicts = 0;
            bus.wake_pending_delivery(recipient).await?;
            loop {
                let record = self.store.get_agent_run(run_id).await?;
                if matches!(
                    record.run.state,
                    RunState::Completed
                        | RunState::Failed
                        | RunState::Cancelled
                        | RunState::Paused
                        | RunState::RecoveryBlocked
                ) || (record.run.state == RunState::Idle && record.resume_session_id.is_none())
                {
                    return Ok(());
                }
                let pending_delivery = if record.run.state == RunState::Idle {
                    self.store.pending_agent_run_inbox_wake(run_id, record.run.revision).await?
                } else {
                    None
                };
                if let Some(delivery_id) = pending_delivery {
                    if self.worktree_changed(&record) || self.admit_record(&record).is_err() {
                        match self
                            .terminal_transition(
                                &record,
                                RunTransition::Failed(RunFailure::WorktreeChanged),
                            )
                            .await
                        {
                            Ok(_) => return Ok(()),
                            Err(error) => {
                                let current = self.store.get_agent_run(run_id).await?;
                                if current.run.revision != record.run.revision {
                                    continue;
                                }
                                return Err(error);
                            }
                        }
                    }
                    #[cfg(feature = "test-support")]
                    if let Some(gates) = &self.idle_wake_before_resume
                        && let Some(gate) = gates.lock().await.take()
                    {
                        gate.reached.notify_one();
                        gate.release.notified().await;
                    }
                    self.store
                        .record_agent_run_inbox_wake(run_id, delivery_id, record.run.revision)
                        .await?;
                    match self.resume(run_id, record.run.revision).await {
                        Ok(_) => {
                            lease_conflicts = 0;
                            #[cfg(feature = "test-support")]
                            if let Some(gate) = &self.idle_wake_after_resume {
                                gate.reached.notify_one();
                                gate.release.notified().await;
                            }
                            continue;
                        }
                        Err(Error::AgentRun {
                            reason:
                                AgentRunError::Capacity
                                | AgentRunError::OutputRetentionCapacity,
                        }) => {
                            lease_conflicts = 0;
                            tokio::select! {
                                () = self.queue_notify.notified() => {}
                                () = tokio::time::sleep(QUEUE_RETRY_INTERVAL) => {}
                            }
                            continue;
                        }
                        Err(Error::AgentRun {
                            reason: AgentRunError::LeaseOccupied { .. },
                        }) => {
                            let delay = if lease_conflicts < INBOX_LEASE_FAST_RETRIES {
                                lease_conflicts += 1;
                                QUEUE_RETRY_INTERVAL
                            } else {
                                QUEUE_IDLE_INTERVAL
                            };
                            tokio::time::sleep(delay).await;
                            continue;
                        }
                        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {
                            let current = self.store.get_agent_run(run_id).await?;
                            if current.run.state == RunState::Idle {
                                self.terminal_transition(
                                    &current,
                                    RunTransition::Failed(RunFailure::WorktreeChanged),
                                )
                                .await?;
                                return Ok(());
                            }
                            continue;
                        }
                        Err(Error::AgentRun {
                            reason: AgentRunError::SessionUnavailable { .. },
                        }) => {
                            let current = self.store.get_agent_run(run_id).await?;
                            if current.run.state == RunState::Idle {
                                self.terminal_transition(
                                    &current,
                                    RunTransition::Failed(RunFailure::SessionUnavailable),
                                )
                                .await?;
                                return Ok(());
                            }
                            continue;
                        }
                        Err(error) => {
                            let current = self.store.get_agent_run(run_id).await?;
                            if current.run.revision != record.run.revision {
                                continue;
                            }
                            return Err(error);
                        }
                    }
                }
                tokio::select! {
                    changed = changes.changed() => {
                        changed.map_err(|_| run_error(AgentRunError::SessionUnavailable {
                            run_id: run_id.to_hex(),
                        }))?;
                        changes.borrow_and_update();
                    }
                    changed = stopped.changed() => {
                        changed.map_err(|_| run_error(AgentRunError::SessionUnavailable {
                            run_id: run_id.to_hex(),
                        }))?;
                        return Ok(());
                    }
                    _ = tokio::time::sleep(QUEUE_IDLE_INTERVAL) => {}
                }
            }
        }
        .await;
        bus.finish_subscription(subscription.subscription_id)?;
        result
    }

    pub fn guest_layer_root(&self) -> Option<&Path> {
        self.history_root.as_deref()
    }

    pub fn with_history_root(mut self, root: PathBuf) -> Self {
        self.history_root = Some(root);
        self
    }

    pub fn with_granted_scope(mut self) -> Self {
        self.granted_only = true;
        self
    }

    fn in_granted_scope(&self, record: &AgentRunRecord) -> bool {
        !self.granted_only
            || self
                .scope
                .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))
                .is_ok()
    }

    fn in_reconciliation_scope(&self, record: &AgentRunRecord) -> bool {
        self.in_granted_scope(record)
            && self
                .reconciliation_repository
                .as_deref()
                .is_none_or(|repository_id| record.run.repository_id == repository_id)
    }

    pub fn with_reconciliation_repository(mut self, repository_id: String) -> Self {
        self.reconciliation_repository = Some(repository_id);
        self
    }

    pub fn with_account_pool(mut self, account_pool: Arc<agents::AccountPool>) -> Self {
        self.account_pool = Some(account_pool);
        self.durable_account_pool = false;
        self.require_account_pool = false;
        self
    }

    pub fn with_lane_dispatcher(mut self, dispatcher: Arc<LaneDispatcher>) -> Self {
        self.lane_dispatcher = Some(dispatcher);
        self.lane_profile_root = None;
        self
    }

    pub fn with_durable_account_lanes(mut self, profile_root: PathBuf) -> Self {
        self.account_pool = None;
        self.lane_dispatcher = None;
        self.lane_profile_root = Some(profile_root);
        self.durable_account_pool = true;
        self.require_account_pool = true;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn lane_dispatcher_for_test(&self) -> Option<&LaneDispatcher> {
        self.lane_dispatcher.as_deref()
    }

    #[cfg(feature = "test-support")]
    pub fn lane_profile_root_for_test(&self) -> Option<&Path> {
        self.lane_profile_root.as_deref()
    }

    pub fn with_no_accounts(mut self) -> Self {
        self.account_pool = None;
        self.durable_account_pool = true;
        self.require_account_pool = true;
        self
    }

    pub fn with_model_account_policy(
        mut self,
        account_pool: Arc<agents::AccountPool>,
        model_family: String,
        wait_for_cooling: bool,
    ) -> Self {
        self.account_pool = Some(account_pool);
        self.durable_account_pool = false;
        self.require_account_pool = false;
        self.pool_family = Some(model_family);
        self.pool_wait_for_cooling = wait_for_cooling;
        self
    }

    fn current_account_pool(&self) -> Result<Option<Arc<agents::AccountPool>>> {
        if self.durable_account_pool {
            return agents::AccountPool::load_existing(
                Arc::clone(&self.store),
                Arc::new(agents::SystemAccountPoolClock),
            )
            .map(|pool| pool.map(Arc::new));
        }
        Ok(self.account_pool.clone())
    }

    fn account_lanes_configured(&self) -> bool {
        self.lane_dispatcher.is_some() || self.lane_profile_root.is_some()
    }

    fn account_lanes_active(&self) -> Result<bool> {
        if self.lane_dispatcher.is_some() {
            return Ok(true);
        }
        if self.lane_profile_root.is_none() {
            return Ok(false);
        }
        Ok(self.current_account_pool()?.is_some())
    }

    fn current_lane_dispatcher(
        &self,
        pool: Arc<agents::AccountPool>,
    ) -> Result<Option<Arc<LaneDispatcher>>> {
        if let Some(profile_root) = &self.lane_profile_root {
            let registry = self.store.load_configured_account_registry()?;
            return crate::agent_run_accounts::model_lane_dispatcher(pool, registry, profile_root)
                .map(Some);
        }
        Ok(self.lane_dispatcher.clone())
    }

    fn account_package(&self, record: &AgentRunRecord) -> Result<Option<PoolPackage>> {
        if record.run.required_isolation == IsolationClass::OsSandbox
            || self.injected_credentials.holds(record.run.run_id)?
        {
            return Ok(None);
        }
        if self.current_account_pool()?.is_none() {
            if (self.require_account_pool || self.durable_account_pool)
                && record.run.required_isolation == IsolationClass::MicroVm
            {
                return Err(run_error(AgentRunError::PoolNoAccounts));
            }
            return Ok(None);
        }
        let run = &record.run;
        let family = match &self.pool_family {
            Some(family) => family.clone(),
            None if run.required_isolation == IsolationClass::MicroVm => {
                let cli = if let Some(cli) =
                    record.input.as_ref().and_then(AgentRunInput::selected_cli)
                {
                    cli
                } else if self.account_lanes_configured() {
                    let input = record.input.as_ref().ok_or_else(|| {
                        run_error(AgentRunError::InputUnavailable { run_id: run.run_id.to_hex() })
                    })?;
                    if input.provider_model().is_none() {
                        return Err(run_error(AgentRunError::ModelRequired));
                    }
                    return Err(Error::invalid_agent_run(
                        InvalidRequestSite::AccountLaneModelUnresolved,
                    ));
                } else {
                    self.cli_for_run(run.kind, None)?
                };
                model_family(tool_for_cli(cli)).to_owned()
            }
            None => return Ok(None),
        };
        Ok(Some(
            PoolPackage::new(
                run.run_id,
                family,
                record.input.as_ref().and_then(|input| input.account_pin()).cloned(),
                self.pool_wait_for_cooling,
            )?
            .enable_fallback_on_limit(),
        ))
    }

    fn acquire_account(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<(Option<AccountLeaseGuard>, Option<LaneLaunch>)>> {
        let Some(package) = self.account_package(record)? else {
            return self.injected_lane_launch(record).map(|launch| Some((None, launch)));
        };
        let pool = self.current_account_pool()?.ok_or_else(persistence)?;
        match pool.acquire_for_dispatch(&package)? {
            PoolAdmission::Queued => Ok(None),
            PoolAdmission::Leased(lease) => {
                let lease = AccountLeaseGuard::new(Arc::clone(&pool), lease);
                self.prepare_account_dispatch(record, &package, pool, lease).map(Some)
            }
        }
    }

    fn prepare_account_dispatch(
        &self,
        record: &AgentRunRecord,
        package: &PoolPackage,
        pool: Arc<agents::AccountPool>,
        lease: AccountLeaseGuard,
    ) -> Result<(Option<AccountLeaseGuard>, Option<LaneLaunch>)> {
        let Some(dispatcher) = self.current_lane_dispatcher(pool)? else {
            return Ok((Some(lease), None));
        };
        let (model, request) = launch_request(record)?;
        let dispatch = dispatcher.prepare_leased(package, &model, &request, lease)?;
        Ok((Some(dispatch.lease), Some(dispatch.launch)))
    }

    fn subscription_tool(
        &self,
        run_id: AgentRunId,
        lease: Option<&AccountLeaseGuard>,
    ) -> Result<AccountToolKind> {
        match lease {
            Some(lease) => Ok(lease.leased_account()?.tool),
            None => Ok(self.injected_credentials.egress(run_id)?.ok_or_else(persistence)?.0),
        }
    }

    fn injected_lane_launch(&self, record: &AgentRunRecord) -> Result<Option<LaneLaunch>> {
        let (IsolationClass::MicroVm, Some((tool, account))) =
            (record.run.required_isolation, self.injected_credentials.egress(record.run.run_id)?)
        else {
            return Ok(None);
        };
        let (model, request) = launch_request(record)?;
        agents::injected_subscription_launch(tool, &model, &request, &account).map(Some)
    }

    fn dispatch_fallback(
        &self,
        run_id: AgentRunId,
        lease: AccountLeaseGuard,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            let _dispatch = self.dispatch_lock.lock().await;
            self.dispatch_fallback_inner(run_id, lease).await
        })
    }

    async fn dispatch_fallback_inner(
        &self,
        run_id: AgentRunId,
        mut lease: AccountLeaseGuard,
    ) -> Result<()> {
        let record = self.store.get_agent_run(run_id).await?;
        if record.run.state != RunState::Queued {
            return Ok(());
        }
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.fallback_after_account_acquire {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        lease.release()?;
        self.drain_queue_locked(None).await?;
        #[cfg(feature = "test-support")]
        self.state_notify.notify_waiters();
        Ok(())
    }

    fn dispatch_capacity(&self, record: &AgentRunRecord) -> Result<usize> {
        let worker_limit = self.leases.capacity();
        let configured = crate::operational_settings::app_settings(self.store.as_ref())?
            .agents
            .max_concurrent_agents as usize;
        let Some(package) = self.account_package(record)? else {
            return Ok(self.capacity.min(configured).min(worker_limit));
        };
        let pool = self.current_account_pool()?.ok_or_else(persistence)?;
        Ok(self
            .capacity
            .min(configured)
            .min(pool.capacity(&package.model_family)?)
            .min(worker_limit))
    }

    pub fn select_runner(&self, isolation: IsolationClass) -> Result<Arc<dyn AgentRunner>> {
        self.select_backend(isolation).map(|(runner, _)| runner)
    }

    fn select_backend(
        &self,
        isolation: IsolationClass,
    ) -> Result<(Arc<dyn AgentRunner>, Arc<RunLifecycle>)> {
        if isolation == IsolationClass::MicroVm {
            self.refresh_micro_vm()?;
            if let Some(reason) = self.micro_vm_refusal() {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation.to_string(),
                    micro_vm_refusal: Some(reason),
                }));
            }
        }
        let backend = self.backend.borrow();
        let runner = backend.runner_for(isolation).ok_or_else(|| {
            run_error(AgentRunError::IsolationUnavailable {
                required: isolation.to_string(),
                micro_vm_refusal: self.recorded_refusal_for(isolation),
            })
        })?;
        let lifecycle = backend.lifecycle_for(isolation).ok_or_else(persistence)?;
        #[cfg(feature = "test-support")]
        if isolation == IsolationClass::DirectProcess {
            return Ok((runner, lifecycle));
        }
        if !matches!(isolation, IsolationClass::MicroVm | IsolationClass::OsSandbox) {
            return Err(isolation_unavailable());
        }
        Ok((runner, lifecycle))
    }

    pub fn set_micro_vm_refusal(&mut self, reason: Option<MicroVmRefusal>) {
        self.backend.send_modify(|backend| backend.micro_vm_refusal = reason);
    }

    fn runner(&self) -> Arc<dyn AgentRunner> {
        Arc::clone(&self.backend.borrow().runner)
    }

    fn runner_configured(&self) -> bool {
        self.backend.borrow().runner_configured
    }

    fn micro_vm_runner_attached(&self) -> bool {
        self.backend.borrow().micro_vm_runner_attached
    }

    fn micro_vm_refusal(&self) -> Option<MicroVmRefusal> {
        self.backend.borrow().micro_vm_refusal
    }

    fn refresh_micro_vm(&self) -> Result<()> {
        let Some(redetector) = &self.micro_vm_redetector else {
            return Ok(());
        };
        let _redetecting = self.redetect_lock.lock().map_err(|_| persistence())?;
        let current = self.backend.borrow();
        let digest =
            current.manifest_digest.as_deref().filter(|_| current.micro_vm_refusal.is_none());
        let detection = redetector(digest);
        drop(current);
        match detection {
            MicroVmDetection::Refused(reason) => {
                self.backend.send_modify(|backend| backend.micro_vm_refusal = Some(reason));
            }
            MicroVmDetection::Available(runner) => {
                self.backend.send_modify(|backend| backend.attach_micro_vm(&self.store, runner));
            }
            MicroVmDetection::Unchanged => {}
        }
        Ok(())
    }

    pub fn recorded_micro_vm_refusal(&self) -> Option<MicroVmRefusal> {
        self.micro_vm_refusal()
    }

    fn recorded_refusal_for(&self, isolation: IsolationClass) -> Option<MicroVmRefusal> {
        match isolation {
            IsolationClass::MicroVm => self.micro_vm_refusal(),
            IsolationClass::DirectProcess | IsolationClass::OsSandbox => None,
        }
    }

    pub fn micro_vm_refusal_for(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
    ) -> Result<Option<MicroVmRefusal>> {
        match self.select_runner(IsolationClass::MicroVm) {
            Ok(_) => {}
            Err(Error::AgentRun {
                reason: AgentRunError::IsolationUnavailable { micro_vm_refusal, .. },
            }) => {
                return Ok(Some(match micro_vm_refusal {
                    Some(reason) => reason,
                    None => MicroVmRefusal::RunnerUnavailable,
                }));
            }
            Err(error) => return Err(error),
        }
        let cli = self.cli_for_run(kind, input)?;
        match self.current_launch()?.resolve_guest_run(cli) {
            Ok(_) => Ok(None),
            Err(Error::MicroVmRefused { reason, .. }) => Ok(Some(reason)),
            Err(error) => Err(error),
        }
    }

    pub fn isolation_status_for(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
    ) -> Result<(Option<IsolationClass>, Option<MicroVmRefusal>)> {
        let fallback_reason = self.micro_vm_refusal_for(kind, input)?;
        if fallback_reason.is_none() {
            return Ok((Some(IsolationClass::MicroVm), None));
        }
        match self.current_launch()?.resolve_configured_local_task() {
            Ok(_) => {}
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. }) => {
                return Ok((None, fallback_reason));
            }
            Err(Error::MicroVmRefused { reason, .. }) => return Ok((None, Some(reason))),
            Err(error) => return Err(error),
        }
        let effective_backend = match self.select_runner(IsolationClass::OsSandbox) {
            Ok(_) => Some(IsolationClass::OsSandbox),
            Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => None,
            Err(error) => return Err(error),
        };
        Ok((effective_backend, fallback_reason))
    }

    pub fn effective_isolation(&self) -> Result<IsolationClass> {
        self.effective_isolation_for(RunKind::Reviewer, None)
    }

    pub fn effective_isolation_for(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
    ) -> Result<IsolationClass> {
        let cli = self.cli_for_run(kind, input)?;
        let micro_vm_refusal = match self.select_runner(IsolationClass::MicroVm) {
            Ok(_) => {
                self.current_launch()?.resolve_guest_run(cli)?;
                self.validate_micro_vm_model(cli, input)?;
                return Ok(IsolationClass::MicroVm);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => {
                error
            }
            Err(error) => return Err(error),
        };
        match self.current_launch()?.resolve_configured_local_task() {
            Ok(_) => {}
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. }) => {
                return Err(micro_vm_refusal);
            }
            Err(error) => return Err(error),
        }
        match self.select_runner(IsolationClass::OsSandbox) {
            Ok(_) => Ok(IsolationClass::OsSandbox),
            Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => {
                Err(micro_vm_refusal)
            }
            Err(error) => Err(error),
        }
    }

    pub fn local_reviewer_available(&self) -> Result<bool> {
        let account_pool_available =
            !self.require_account_pool || self.current_account_pool()?.is_some();
        let isolation = match self.effective_isolation() {
            Ok(isolation) => isolation,
            Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => {
                return Ok(false);
            }
            Err(Error::MicroVmRefused { .. }) => return Ok(false),
            Err(error) => return Err(error),
        };
        let cli = self.cli_for_run(RunKind::Reviewer, None)?;
        match self.resolve_run_launch(isolation, cli) {
            Ok(_) => {}
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. }) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        Ok(self.mcp_host.is_some() && account_pool_available)
    }

    fn cli_for_run(&self, kind: RunKind, input: Option<&AgentRunInput>) -> Result<AgentCli> {
        if let Some(cli) = input.and_then(AgentRunInput::selected_cli) {
            return Ok(cli);
        }
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        crate::operational_settings::cli_for_role(&settings, kind)
    }

    fn model_for(&self, cli: AgentCli) -> Result<ModelField> {
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        crate::operational_settings::model_for_cli(&settings, cli)
            .ok_or_else(|| run_error(AgentRunError::ModelRequired))
    }

    pub fn pin_run_cli(&self, kind: RunKind, input: AgentRunInput) -> Result<AgentRunInput> {
        let cli = self.cli_for_run(kind, None)?;
        let input = match input.selected_cli() {
            Some(original) if original != cli => {
                let pin = match input.account_pin() {
                    Some(pin) => {
                        let registry = self.store.load_configured_account_registry()?;
                        let tool = tool_for_cli(cli);
                        let bound =
                            registry.accounts().iter().any(|a| &a.id == pin && a.tool == tool);
                        bound.then_some(pin)
                    }
                    None => None,
                };
                without_model(&input, pin)?
            }
            _ => input,
        };
        Ok(input.with_selected_cli(cli))
    }

    fn validate_micro_vm_model(&self, cli: AgentCli, input: Option<&AgentRunInput>) -> Result<()> {
        if !self.micro_vm_runner_attached()
            || input.and_then(AgentRunInput::provider_model).is_some()
        {
            return Ok(());
        }
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        if crate::operational_settings::model_for_cli(&settings, cli).is_none() {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::MissingModel,
            });
        }
        Ok(())
    }

    fn resolve_run_launch(
        &self,
        isolation: IsolationClass,
        cli: AgentCli,
    ) -> Result<agents::RunLaunch> {
        match isolation {
            IsolationClass::OsSandbox => self
                .current_launch()?
                .resolve_configured_local_task()
                .map(agents::RunLaunch::HostProcess),
            IsolationClass::MicroVm => {
                self.current_launch()?.resolve_guest_run(cli).map(agents::RunLaunch::Guest)
            }
            IsolationClass::DirectProcess => self
                .current_launch()?
                .resolve_configured_local_task()
                .map(agents::RunLaunch::HostProcess)
                .map_err(|error| match error {
                    Error::MicroVmRefused {
                        reason: MicroVmRefusal::MissingLaunchProfile, ..
                    } => isolation_unavailable(),
                    error => error,
                }),
        }
    }

    pub async fn submit(&self, request: AgentRunRequest) -> Result<AgentRun> {
        self.submit_with_author_isolation(request, false).await
    }

    async fn submit_with_author_isolation(
        &self,
        request: AgentRunRequest,
        automatic_author_isolation: bool,
    ) -> Result<AgentRun> {
        self.refresh_micro_vm()?;
        let dispatch = Arc::clone(&self.dispatch_lock).lock_owned().await;
        let run =
            Box::pin(self.admit_submission(request, automatic_author_isolation, false)).await?;
        if run.state != RunState::Queued {
            return Ok(run);
        }
        self.spawn_submitted_dispatch(run.run_id, Some(dispatch))
            .await
            .map_err(|_| persistence())??;
        Ok(self.store.get_agent_run(run.run_id).await?.run)
    }

    pub async fn submit_external_admitted(&self, request: AgentRunRequest) -> Result<AgentRun> {
        self.submit_external_admitted_with_credential(request, None).await
    }

    pub async fn submit_external_admitted_with_credential(
        &self,
        request: AgentRunRequest,
        credential: Option<SelectedCliProfile>,
    ) -> Result<AgentRun> {
        if request.kind == RunKind::Conflict {
            return Err(Error::ConflictAgentRefused {
                reason: ConflictAgentRefusal::InvalidBundle,
            });
        }
        let run_id = request.run_id;
        let inserted = match credential {
            Some(credential) => {
                match self.store.get_agent_run(run_id).await {
                    Ok(_) => {
                        return Err(Error::invalid_agent_run(
                            InvalidRequestSite::RunRequestMismatch,
                        ));
                    }
                    Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => {}
                    Err(error) => return Err(error),
                }
                let tool = tool_for_cli(self.cli_for_run(request.kind, Some(&request.input))?);
                let account = request
                    .input
                    .account_pin()
                    .cloned()
                    .ok_or_else(|| run_error(AgentRunError::AccountCredentialUnavailable))?;
                if !self.injected_credentials.insert_if_absent(run_id, credential, tool, account)? {
                    return Err(Error::invalid_agent_run(InvalidRequestSite::RunRequestMismatch));
                }
                true
            }
            None => false,
        };
        let admitted = Box::pin(self.admit_submission(request, false, inserted)).await;
        let queued = matches!(&admitted, Ok(run) if run.state == RunState::Queued);
        if inserted && !queued {
            self.injected_credentials.forget(run_id)?;
        }
        let run = admitted?;
        if !queued {
            return Ok(run);
        }
        self.spawn_submitted_dispatch(run.run_id, None);
        Ok(run)
    }

    fn spawn_submitted_dispatch(
        &self,
        run_id: AgentRunId,
        dispatch: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> tokio::task::JoinHandle<Result<(bool, bool)>> {
        let services = self.clone();
        tokio::spawn(async move {
            let _dispatch = match dispatch {
                Some(dispatch) => dispatch,
                None => Arc::clone(&services.dispatch_lock).lock_owned().await,
            };
            let result = Box::pin(services.drain_queue_locked(Some(run_id))).await;
            if let Err(error) = &result {
                eprintln!("agent run queue drain failed while submitting {run_id}: {error}");
            }
            result
        })
    }

    async fn settle_dispatch_error(&self, run_id: AgentRunId, error: &Error) -> Result<()> {
        let current = self.store.get_agent_run(run_id).await?;
        if !matches!(current.run.state, RunState::Queued | RunState::Preparing) {
            return Ok(());
        }
        if current.run.state == RunState::Queued
            && matches!(
                error,
                Error::AgentRun {
                    reason: AgentRunError::Capacity
                        | AgentRunError::OutputRetentionCapacity
                        | AgentRunError::LeaseOccupied { .. }
                        | AgentRunError::RevisionConflict { .. }
                } | Error::RepositoryCheckoutCoordinationBusy { .. }
                    | Error::RepositoryLeaseBusy { .. }
                    | Error::RepositoryScopeBusy
            )
        {
            return Ok(());
        }
        let failed = match transition_record_async(
            self.store.as_ref(),
            &current,
            launch_error_transition(error),
        )
        .await
        {
            Ok(failed) => failed,
            Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if failed.state == RunState::Failed {
            self.store.release_agent_run_pending_output(run_id).await?;
            if failed.worktree_id.is_some() && failed.disposition == WorktreeDisposition::Active {
                let current = self.store.get_agent_run(run_id).await?;
                transition_record_async(
                    self.store.as_ref(),
                    &current,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                )
                .await?;
            }
        }
        #[cfg(feature = "test-support")]
        self.state_notify.notify_waiters();
        Ok(())
    }

    async fn admit_submission(
        &self,
        request: AgentRunRequest,
        automatic_author_isolation: bool,
        injected: bool,
    ) -> Result<AgentRun> {
        if request.kind == RunKind::Author {
            let _ = parse_author_task(&request.task_ref)?;
        }
        let mut request =
            if automatic_author_isolation { request } else { self.authorize_request(request)? };
        let stored_input = match self.store.get_agent_run(request.run_id).await {
            Ok(record) => Some(record.input.ok_or_else(|| {
                Error::invalid_agent_run(InvalidRequestSite::StoredRunInputMissing)
            })?),
            Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => None,
            Err(error) => return Err(error),
        };
        if let Some(input) = stored_input {
            if request.input.provider_model().is_none()
                && let Some(model) = input.provider_model()
            {
                request.input = request.input.with_provider_model(model.clone());
            }
            if let Some(cli) = input.selected_cli() {
                request.input = request.input.with_selected_cli(cli);
            } else if automatic_author_isolation {
                request.input = self.pin_run_cli(request.kind, request.input)?;
            }
        } else {
            if let Some(selected) = request.input.selected_cli() {
                let configured = self.cli_for_run(request.kind, None)?;
                if selected != configured {
                    return Err(Error::invalid_agent_run(InvalidRequestSite::SelectedCliMismatch));
                }
            }
            let account_lanes_active = self.account_lanes_active()?;
            if account_lanes_active
                || request.required_isolation == IsolationClass::MicroVm
                || automatic_author_isolation
            {
                let cli = self.cli_for_run(request.kind, Some(&request.input))?;
                if account_lanes_active && request.input.provider_model().is_none() {
                    request.input = request.input.with_provider_model(self.model_for(cli)?);
                }
                request.input = request.input.with_selected_cli(cli);
            }
        }
        if automatic_author_isolation && request.kind == RunKind::Author {
            request.required_isolation =
                self.effective_isolation_for(request.kind, Some(&request.input))?;
            request = self.authorize_request(request)?;
        }
        if request.required_isolation == IsolationClass::MicroVm
            && self.micro_vm_runner_attached()
            && request.input.provider_model().is_none()
        {
            let cli = self.cli_for_run(request.kind, Some(&request.input))?;
            request.input = request.input.with_provider_model(self.model_for(cli)?);
        }
        self.select_runner(request.required_isolation)?;
        let cli = self.cli_for_run(request.kind, Some(&request.input))?;
        self.resolve_run_launch(request.required_isolation, cli)?;
        if self.require_account_pool
            && !injected
            && request.required_isolation == IsolationClass::MicroVm
            && self.current_account_pool()?.is_none()
        {
            return Err(run_error(AgentRunError::PoolNoAccounts));
        }
        self.start_queue_worker();
        let run = self.admit_queued(request, injected).await?;
        if let Some(ids) = &self.command_run_ids {
            ids.lock().map_err(|_| persistence())?.insert(run.run_id);
        }
        self.queue_notify.notify_one();
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.submit_after_admission {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        Ok(run)
    }

    pub async fn submit_external(&self, request: AgentRunRequest) -> Result<AgentRun> {
        if request.kind == RunKind::Conflict {
            return Err(Error::ConflictAgentRefused {
                reason: ConflictAgentRefusal::InvalidBundle,
            });
        }
        Box::pin(self.submit(request)).await
    }

    pub async fn submit_external_author(&self, request: AgentRunRequest) -> Result<AgentRun> {
        if request.kind != RunKind::Author {
            return Err(Error::invalid_agent_run(InvalidRequestSite::ExternalAuthorKindMismatch));
        }
        Box::pin(self.submit_with_author_isolation(request, true)).await
    }

    #[cfg(feature = "test-support")]
    pub async fn admit_queued_for_test(&self, request: AgentRunRequest) -> Result<AgentRun> {
        let _dispatch = self.dispatch_lock.lock().await;
        self.admit_queued(request, false).await
    }

    #[cfg(feature = "test-support")]
    pub async fn dispatch_backoff_delay_for_test(
        &self,
        run_id: AgentRunId,
    ) -> Option<std::time::Duration> {
        self.dispatch_backoff.lock().await.delay(run_id)
    }

    #[cfg(feature = "test-support")]
    pub async fn drain_queued_for_test(&self) -> Result<()> {
        let _dispatch = self.dispatch_lock.lock().await;
        Box::pin(self.drain_queue_locked(None)).await.map(|_| ())
    }

    #[cfg(feature = "test-support")]
    pub async fn admit_source_for_test(&self, run_id: AgentRunId) -> Result<()> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_source(&record).map(|_| ())
    }

    #[cfg(feature = "test-support")]
    pub async fn lose_handle_for_test(&self, run_id: AgentRunId) {
        self.live.lock().await.remove(&run_id);
    }

    async fn admit_queued(&self, request: AgentRunRequest, injected: bool) -> Result<AgentRun> {
        if !self.reconciled.load(Ordering::Acquire) {
            return Err(persistence());
        }
        let request = AgentRunRequest::new(
            request.run_id,
            request.repository_path,
            request.kind,
            request.task_ref,
            request.required_isolation,
            request.input,
        )?
        .with_origin(request.display_name, request.provider, request.ticket_ref)?;
        if request.kind == RunKind::Author {
            let _ = parse_author_task(&request.task_ref)?;
        }
        let request = self.authorize_request(request)?;
        let required = request.required_isolation;
        let path = PathBuf::from(&request.repository_path);
        let admission = self.scope.admit(&path)?;
        let request = AgentRunRequest::new(
            request.run_id,
            admission.canonical().to_str().ok_or_else(persistence)?.to_owned(),
            request.kind,
            request.task_ref,
            required,
            request.input,
        )?
        .with_origin(request.display_name, request.provider, request.ticket_ref)?;
        let path = admission.canonical().to_path_buf();
        let common = admission.common().to_path_buf();
        let repository_id = repository_id(admission.common())?;
        let scope = Arc::clone(&self.scope);
        let store = Arc::clone(&self.store);
        let serial = Arc::clone(&self.admission);
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        self.scheduler
            .run_mutation(
                MutationInterruption::Unsupported,
                Some(common.clone()),
                Some(crate::jobs::named_job_for_scope(
                    &format!("agent-run-start-{}", request.run_id),
                    &common,
                )?),
                move |job| {
                    let _serial = serial.lock().map_err(|_| persistence())?;
                    if let Some(existing) =
                        existing_run(&runtime, store.as_ref(), &request, &repository_id)?
                    {
                        if injected {
                            return Err(Error::invalid_agent_run(
                                InvalidRequestSite::RunRequestMismatch,
                            ));
                        }
                        job.checkpoint()?;
                        scope.admit(&path)?;
                        return Ok(existing);
                    }
                    scope.admit(&path)?;
                    job.checkpoint()?;
                    let run_id = request.run_id;
                    let now = now_ms()?;
                    let record = AgentRunRecord {
                        run: AgentRun {
                            run_id,
                            run_group_id: RunGroupId::new(run_id.to_hex())?,
                            repository_id: repository_id.clone(),
                            display_name: request.display_name.clone(),
                            provider: request.provider.clone(),
                            ticket_ref: request.ticket_ref.clone(),
                            worktree_id: None,
                            worktree_path: None,
                            kind: request.kind,
                            state: RunState::Queued,
                            required_isolation: required,
                            actual_isolation: None,
                            attempt: RunAttempt::new(FIRST_ATTEMPT),
                            revision: FIRST_REVISION,
                            disposition: WorktreeDisposition::None,
                            failure: None,
                            waiting_reset_at_ms: None,
                            created_at_ms: now,
                            updated_at_ms: now,
                        },
                        resume_session_id: None,
                        source_worktree_path: Some(request.repository_path.clone()),
                        task_ref: request.task_ref.clone(),
                        input: Some(request.input.clone()),
                        worktree_admin_identity: None,
                        lease_id: None,
                        lease_fence: None,
                        owner_instance_id: None,
                        ended_at_ms: None,
                    };
                    record.run.validate()?;
                    let inserted = if injected {
                        runtime.block_on(store.insert_injected_agent_run(record.clone()))
                    } else {
                        runtime.block_on(store.insert_agent_run(record.clone()))
                    };
                    match inserted {
                        Ok(()) => Ok(record.run),
                        Err(error) => {
                            match existing_run(&runtime, store.as_ref(), &request, &repository_id)?
                            {
                                Some(_) if injected => Err(Error::invalid_agent_run(
                                    InvalidRequestSite::RunRequestMismatch,
                                )),
                                Some(existing) => Ok(existing),
                                None => Err(error),
                            }
                        }
                    }
                },
            )
            .await
    }

    fn authorize_request(&self, request: AgentRunRequest) -> Result<AgentRunRequest> {
        let provenance = if self.current_launch()?.proves_local_task_ref(&request.task_ref) {
            RunProvenance::Local
        } else {
            RunProvenance::ThirdParty
        };
        let required = require_isolation(request.kind, provenance)?;
        if request.required_isolation == IsolationClass::DirectProcess
            && required == IsolationClass::MicroVm
        {
            return Err(isolation_unavailable());
        }
        let required = if self.select_runner(IsolationClass::OsSandbox).is_ok()
            && request.required_isolation == IsolationClass::OsSandbox
        {
            let admission = self.scope.admit(Path::new(&request.repository_path))?;
            self.require_os_sandbox_opt_in(admission.common())?;
            IsolationClass::OsSandbox
        } else if request.required_isolation == IsolationClass::OsSandbox {
            return Err(isolation_unavailable());
        } else {
            required
        };
        #[cfg(feature = "test-support")]
        let required = if request.required_isolation == IsolationClass::DirectProcess
            && self.runner_configured()
            && self.runner().supports_isolation(IsolationClass::DirectProcess)
        {
            IsolationClass::DirectProcess
        } else if request.required_isolation == IsolationClass::MicroVm
            && self.runner_configured()
            && self.runner().supports_isolation(IsolationClass::MicroVm)
        {
            IsolationClass::MicroVm
        } else {
            required
        };
        AgentRunRequest::new(
            request.run_id,
            request.repository_path,
            request.kind,
            request.task_ref,
            required,
            request.input,
        )?
        .with_origin(request.display_name, request.provider, request.ticket_ref)
    }

    fn require_os_sandbox_opt_in(&self, common_directory: &Path) -> Result<()> {
        self.scope.require_granted_common_directory(common_directory)?;
        if !crate::repository_settings::read(self.store.as_ref(), common_directory)?
            .os_sandbox_agents()
        {
            return Err(isolation_unavailable());
        }
        Ok(())
    }

    async fn try_dispatch_locked(
        &self,
        run: AgentRun,
        launch: agents::RunLaunch,
        in_flight_admissions: &HashSet<AgentRunId>,
    ) -> Result<AgentRun> {
        let mut record = self.store.get_agent_run(run.run_id).await?;
        if record.run.state != RunState::Queued || record.run.revision != run.revision {
            return Ok(record.run);
        }
        if record.owner_instance_id.is_some() {
            transition_record_async(self.store.as_ref(), &record, RunTransition::Requeued).await?;
            record = self.store.get_agent_run(run.run_id).await?;
        }
        if self.admit_source(&record).is_err() {
            self.fail_queued(run.run_id, RunFailure::SourceUnavailable).await?;
            return Ok(self.store.get_agent_run(run.run_id).await?.run);
        }
        if self.worktree_changed(&record) {
            self.fail_queued(run.run_id, RunFailure::WorktreeChanged).await?;
            return Ok(self.store.get_agent_run(run.run_id).await?.run);
        }
        if record.run.required_isolation == IsolationClass::MicroVm {
            let input = record.input.as_ref().ok_or_else(|| {
                run_error(AgentRunError::InputUnavailable { run_id: run.run_id.to_hex() })
            })?;
            match validate_guest_run_input(input) {
                Ok(()) => {}
                Err(
                    error @ Error::MicroVmRefused {
                        reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                        ..
                    },
                ) => {
                    self.fail_queued(
                        run.run_id,
                        RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                    )
                    .await?;
                    return Err(error);
                }
                Err(error @ Error::AgentTooling { reason }) => {
                    self.fail_queued(run.run_id, tooling_run_failure(reason)).await?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        let run = record.run.clone();
        let awaiting_approval = match self.awaiting_tool_approval(&run).await {
            Ok(awaiting_approval) => awaiting_approval,
            Err(error @ Error::AgentTooling { reason }) => {
                self.fail_queued(run.run_id, tooling_run_failure(reason)).await?;
                return Err(error);
            }
            Err(error) => {
                if self.admit_source(&record).is_err() {
                    self.fail_queued(run.run_id, RunFailure::SourceUnavailable).await?;
                    return Ok(self.store.get_agent_run(run.run_id).await?.run);
                }
                return Err(error);
            }
        };
        if awaiting_approval {
            return Ok(run);
        }
        let capacity = match self.dispatch_capacity(&record) {
            Ok(capacity) => capacity,
            Err(error @ Error::AgentRun { reason: AgentRunError::ModelRequired }) => {
                self.fail_queued(run.run_id, RunFailure::ModelRequired).await?;
                return Err(error);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::InvalidRequest { site } }) => {
                self.fail_queued(run.run_id, RunFailure::InvalidRequestAt(site)).await?;
                return Err(error);
            }
            Err(
                error @ Error::AgentRun {
                    reason:
                        AgentRunError::PoolNoAccounts | AgentRunError::PoolBindingCapExceeded { .. },
                },
            ) => {
                self.fail_queued(run.run_id, RunFailure::Admission).await?;
                return Err(error);
            }
            Err(
                error @ Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                    ..
                },
            ) => {
                self.fail_queued(
                    run.run_id,
                    RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                )
                .await?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let (occupied, repository_conflict) =
            active_run_counts(self.store.as_ref(), &run, in_flight_admissions).await?;
        if occupied
            >= self.capacity.min(self.leases.capacity()).min(
                crate::operational_settings::app_settings(self.store.as_ref())?
                    .agents
                    .max_concurrent_agents as usize,
            )
            || (capacity > 0 && occupied >= capacity)
            || repository_conflict.is_some()
        {
            return Ok(run);
        }
        if self.live.lock().await.values().any(|entry| {
            entry.repository_id == run.repository_id
                && !(run.kind == RunKind::Author
                    && run.required_isolation == IsolationClass::MicroVm
                    && entry.kind == RunKind::Author
                    && entry.required_isolation == IsolationClass::MicroVm)
        }) {
            return Ok(run);
        }
        if self.store.agent_run_has_unread_output(run.run_id).await? {
            return Err(run_error(AgentRunError::OutputUnread { run_id: run.run_id.to_hex() }));
        }
        let grant = match self.claim_run_grant(&run).await? {
            RunClaim::Granted(grant) => grant,
            RunClaim::Settled(settled) => return Ok(*settled),
        };
        let session = record.resume_session_id.clone();
        let account = self.acquire_account(&record);
        let account = match account {
            Ok(account) => account,
            Err(error @ Error::AgentTooling { reason }) => {
                self.fail_queued(run.run_id, tooling_run_failure(reason)).await?;
                return Err(error);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::InvalidRequest { site } }) => {
                self.fail_queued(run.run_id, RunFailure::InvalidRequestAt(site)).await?;
                return Err(error);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::ModelRequired }) => {
                self.fail_queued(run.run_id, RunFailure::ModelRequired).await?;
                return Err(error);
            }
            Err(
                error @ Error::AgentRun {
                    reason:
                        AgentRunError::PoolNoAccounts | AgentRunError::PoolBindingCapExceeded { .. },
                },
            ) => {
                self.fail_queued(run.run_id, RunFailure::Admission).await?;
                return Err(error);
            }
            Err(
                error @ Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                    ..
                },
            ) => {
                self.fail_queued(
                    run.run_id,
                    RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                )
                .await?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let Some((account_lease, mut lane_launch)) = account else {
            return Ok(run);
        };
        if let Some(session) = session {
            let resumed = async {
                let Some(LaneLaunch::Subscription(command)) = lane_launch.as_ref() else {
                    return Err(run_error(AgentRunError::SessionUnavailable {
                        run_id: run.run_id.to_hex(),
                    }));
                };
                let model = command.input.provider_model().cloned().ok_or_else(|| {
                    run_error(AgentRunError::SessionUnavailable { run_id: run.run_id.to_hex() })
                })?;
                let input = if self.store.agent_run_has_active_inbox_wake(run.run_id).await? {
                    inbox_wake_input(model.clone())?
                } else {
                    command.input.clone()
                };
                let request = AgentLaunchRequest::new(
                    input,
                    vec![model.clone()],
                    command
                        .environment
                        .iter()
                        .filter(|(key, _)| key != ANTHROPIC_BASE_URL_KEY)
                        .cloned()
                        .collect(),
                )?;
                let tool = self.subscription_tool(run.run_id, account_lease.as_ref())?;
                let driver: Box<dyn AgentCliDriver> = match tool {
                    AccountToolKind::ClaudeCode => Box::new(ClaudeCodeDriver::new(model)),
                    AccountToolKind::Codex => Box::new(CodexDriver::new(model, None)),
                };
                driver.resume_session(&session, &AgentResumeRequest::new(request)).await.map_err(
                    |error| match error {
                        error @ Error::MicroVmRefused {
                            reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                            ..
                        } => error,
                        _ => run_error(AgentRunError::SessionUnavailable {
                            run_id: run.run_id.to_hex(),
                        }),
                    },
                )
            }
            .await;
            match resumed {
                Ok(command) => lane_launch = Some(LaneLaunch::Subscription(command)),
                Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } }) => {
                    self.fail_queued(run.run_id, RunFailure::SessionUnavailable).await?;
                    return Ok(self.store.get_agent_run(run.run_id).await?.run);
                }
                Err(
                    error @ Error::MicroVmRefused {
                        reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                        ..
                    },
                ) => {
                    self.fail_queued(
                        run.run_id,
                        RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                    )
                    .await?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        match Box::pin(self.dispatch(run.clone(), launch, grant, account_lease, lane_launch)).await
        {
            Err(
                error @ Error::AgentRun {
                    reason:
                        AgentRunError::PoolNoAccounts | AgentRunError::PoolBindingCapExceeded { .. },
                },
            ) => {
                self.fail_queued(run.run_id, RunFailure::Admission).await?;
                Err(error)
            }
            other => other,
        }
    }

    async fn awaiting_tool_approval(&self, run: &AgentRun) -> Result<bool> {
        let repository_identity =
            repository_identity_from_directory(Path::new(&run.repository_id))?;
        let activations =
            list_server_activations(self.store.as_ref(), repository_identity.as_str()).await?;
        if !activations.iter().any(|activation| activation.active()) {
            return Ok(false);
        }
        let record = self.store.get_agent_run(run.run_id).await?;
        let path = PathBuf::from(record.source_worktree_path.ok_or_else(persistence)?);
        let admission = self.scope.admit(&path).map_err(|_| {
            run_error(AgentRunError::WorktreeChanged { run_id: run.run_id.to_hex() })
        })?;
        if admission.common() != Path::new(&run.repository_id) || admission.canonical() != path {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run.run_id.to_hex() }));
        }
        let path_text = path.to_str().ok_or_else(persistence)?;
        let branch_name = match current_worktree_branch(path_text).map_err(|_| {
            run_error(AgentRunError::WorktreeChanged { run_id: run.run_id.to_hex() })
        })? {
            WorktreeBranch::Named(name) => Some(name),
            WorktreeBranch::Detached => None,
        };
        let layers =
            self.store.list_repository_configurations(repository_identity.as_str()).await?;
        let worktree_identity = repository_identity_from_directory(&path)?;
        let effective = resolve_configuration(
            &layers,
            &ResolutionContext {
                branch_name,
                worktree_identity: Some(worktree_identity.as_str().to_owned()),
            },
        )
        .map_err(|_| Error::AgentTooling {
            reason: AgentToolingRejection::ServerActivationRejected,
        })?;
        validate_active_server_definitions(&effective, &activations, &path)?;
        let configuration_digest = effective_configuration_digest(&effective)?;
        let approvals = matching_tool_approvals(
            self.store.as_ref(),
            run.run_id,
            repository_identity.as_str(),
            &configuration_digest,
        )
        .await?;
        let template = RoleToolTemplate::new(match run.kind {
            RunKind::Author => AgentRole::Author,
            RunKind::Reviewer => AgentRole::Reviewer,
            RunKind::Conflict => AgentRole::Conflict,
            RunKind::LocalTask | RunKind::UserLayerBuild => return Ok(false),
        });
        Ok(!approvals.iter().any(|tool| template.tools().contains(tool)))
    }

    #[cfg(feature = "test-support")]
    pub async fn awaiting_tool_approval_for_test(&self, run: &AgentRun) -> Result<bool> {
        self.awaiting_tool_approval(run).await
    }

    async fn claim_run_grant(&self, run: &AgentRun) -> Result<RunClaim> {
        let run_id = run.run_id;
        let record = self.store.get_agent_run(run_id).await?;
        if record.run.revision != run.revision || record.run.state != RunState::Queued {
            return Ok(RunClaim::Settled(Box::new(record.run)));
        }
        let admission = match self.admit_source(&record) {
            Ok(admission) => Arc::new(admission),
            Err(_) => {
                self.fail_queued(run_id, RunFailure::SourceUnavailable).await?;
                return Ok(RunClaim::Settled(Box::new(
                    self.store.get_agent_run(run_id).await?.run,
                )));
            }
        };
        let path = admission.canonical().to_path_buf();
        let repository_path = path.to_str().ok_or_else(persistence)?.to_owned();
        let owner = format!("{RUN_OWNER_PREFIX}{run_id}");
        let worktree_path = agent_worktree_path(&repository_path, run_id)?;
        let gate = LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases));
        let permit = Arc::new(
            gate.acquire_run_lease(
                Arc::clone(&admission),
                &owner,
                &record.task_ref,
                &worktree_path,
            )
            .map_err(map_lease_conflict)?,
        );
        Ok(RunClaim::Granted(RunGrant { permit, admission, repository_path, owner }))
    }

    async fn dispatch(
        &self,
        run: AgentRun,
        mut launch: agents::RunLaunch,
        grant: RunGrant,
        account_lease: Option<AccountLeaseGuard>,
        lane_launch: Option<LaneLaunch>,
    ) -> Result<AgentRun> {
        launch.limits_mut().max_runtime = std::time::Duration::from_secs(
            crate::operational_settings::app_settings(self.store.as_ref())?
                .sandboxing
                .runtime_seconds,
        );
        let backend = self.select_backend(run.required_isolation)?;
        if run.required_isolation == IsolationClass::OsSandbox {
            self.require_os_sandbox_opt_in(Path::new(&run.repository_id))?;
        }
        let run_id = run.run_id;
        #[cfg(feature = "test-support")]
        if run.required_isolation == IsolationClass::DirectProcess {
            let record = self.store.get_agent_run(run_id).await?;
            if run.kind != RunKind::LocalTask
                || !self.current_launch()?.proves_local_task_ref(&record.task_ref)
            {
                return Err(isolation_unavailable());
            }
        }
        let result = Box::pin(self.dispatch_with_permit(
            run,
            launch,
            grant,
            backend,
            account_lease,
            lane_launch,
        ))
        .await;
        if let Err(error) = &result {
            self.settle_dispatch_error(run_id, error).await?;
        }
        result
    }

    async fn dispatch_with_permit(
        &self,
        run: AgentRun,
        launch: agents::RunLaunch,
        grant: RunGrant,
        backend: (Arc<dyn AgentRunner>, Arc<RunLifecycle>),
        account_lease: Option<AccountLeaseGuard>,
        lane_launch: Option<LaneLaunch>,
    ) -> Result<AgentRun> {
        let (runner, lifecycle) = backend;
        let run_id = run.run_id;
        let permit = Arc::clone(&grant.permit);
        let repository_path = grant.repository_path.clone();
        let strict_cli_records = matches!(&lane_launch, Some(LaneLaunch::Subscription(_)));
        let observe_cli_limits = strict_cli_records;
        let subscription_cli = observe_cli_limits;
        #[cfg(feature = "test-support")]
        let observe_cli_limits = observe_cli_limits
            || run.required_isolation == IsolationClass::DirectProcess && account_lease.is_some();
        let record = self.store.get_agent_run(run_id).await?;
        let account_package = self.account_package(&record)?;
        let capacity = self.dispatch_capacity(&record)?;
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.before_store_admission
            && let Some(gate) = gate.lock().await.take()
        {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        let observed_mailboxes = if let Some(bus) = &self.bus {
            bus.run_mailbox_revisions(&BusPrincipalId(run_id.to_hex())).await?
        } else {
            Vec::new()
        };
        let prepared = match Box::pin(
            lifecycle.prepare(
                run_id,
                run.revision,
                permit.as_ref(),
                now_ms()?.max(run.updated_at_ms),
                if capacity > 0 {
                    capacity
                } else {
                    self.capacity.min(self.leases.capacity()).min(
                        crate::operational_settings::app_settings(self.store.as_ref())?
                            .agents
                            .max_concurrent_agents as usize,
                    )
                },
                MAX_RETAINED_RUN_OUTPUTS
                    .checked_sub(
                        self.retained_outputs.lock().await.values().map(VecDeque::len).sum(),
                    )
                    .ok_or_else(|| run_error(AgentRunError::OutputRetentionCapacity))?,
            ),
        )
        .await
        {
            Ok(prepared) => prepared,
            Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {
                let current = self.store.get_agent_run(run_id).await?;
                if current.run.state != RunState::Queued {
                    return Ok(current.run);
                }
                return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
            }
            Err(error) => return Err(error),
        };
        drop(permit);
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.before_launch
            && let Some(gate) = gate.lock().await.take()
        {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        #[cfg(feature = "test-support")]
        if self.fail_before_launch {
            return Err(persistence());
        }
        let started = Box::pin(self.start_prepared(
            Arc::clone(&lifecycle),
            prepared.clone(),
            grant,
            launch,
            account_lease.as_ref().map(|guard| guard.lease()).transpose()?.cloned(),
            lane_launch,
        ))
        .await;
        match started {
            Ok((running, handle, host_mcp, permit)) => {
                let handle = Arc::new(handle);
                let stderr_tail = Arc::new(AsyncMutex::new(Vec::new()));
                let transport_cause = Arc::new(AsyncMutex::new(None));
                let mcp_host_exit = Arc::new(McpHostExitSignal {
                    ended: AtomicBool::new(false),
                    relay_exited: AtomicBool::new(false),
                    relay_attached: watch::channel(None).0,
                    relay_closed: Arc::new(RelayExitSignal::default()),
                    setup_failed: AtomicBool::new(false),
                    stderr_tail: Arc::clone(&stderr_tail),
                    transport_cause: Arc::clone(&transport_cause),
                    diagnostic: AsyncMutex::new(None),
                    diagnostic_ready: AtomicBool::new(false),
                    diagnostic_notify: Notify::new(),
                    notify: Notify::new(),
                });
                let cli_session_context = subscription_cli.then(|| {
                    let tool = self.subscription_tool(run_id, account_lease.as_ref())?;
                    let model = prepared
                        .input
                        .as_ref()
                        .and_then(AgentRunInput::provider_model)
                        .cloned()
                        .ok_or_else(persistence)?;
                    Ok::<_, Error>((tool, model))
                });
                let inbox_task = if let (Some(bus), Some((mcp_grant, _))) = (&self.bus, &host_mcp) {
                    let bus = bus.clone();
                    let inbox_handle = Arc::clone(&handle);
                    let inbox_mcp_host_exit = Arc::clone(&mcp_host_exit);
                    let fence_value = mcp_grant.fence();
                    #[cfg(feature = "test-support")]
                    let before_inbox_observe = self.before_inbox_observe.clone();
                    Some(tokio::spawn(async move {
                        let result = async {
                            #[cfg(feature = "test-support")]
                            if let Some(gate) = before_inbox_observe {
                                gate.reached.notify_one();
                                gate.release.notified().await;
                            }
                            let fence = RepositoryLeaseFence::new(fence_value).map_err(|_| {
                                Error::AgentTooling { reason: AgentToolingRejection::StaleGrant }
                            })?;
                            let recipient = BusPrincipalId(run_id.to_hex());
                            let mut observed_mailboxes = observed_mailboxes;
                            let (subscription, mut changes, mut stopped) = bus
                                .subscribe_recipient(recipient.clone(), INBOX_START_SEQUENCE)?;
                            let delivery = async {
                                bus.poll_run_mailbox_revisions(&recipient, &mut observed_mailboxes).await?;
                                let mut observed = bus.pending_delivery_sequences(&recipient).await?;
                                if !observed.is_empty() {
                                    bus.wake_pending_delivery(recipient.clone()).await?;
                                }
                                let mut poll = tokio::time::interval(INBOX_POLL_INTERVAL);
                                poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                                let initial_revision = *changes.borrow_and_update();
                                if initial_revision > 0 {
                                    match send_inbox_doorbell_live(&inbox_handle, &inbox_mcp_host_exit, fence, initial_revision).await? {
                                        DoorbellOutcome::Delivered => {}
                                        DoorbellOutcome::RunEnded => return Ok(None),
                                        DoorbellOutcome::Failed(failure) => return Ok(Some(failure)),
                                    }
                                }
                                loop {
                                    let notified = inbox_mcp_host_exit.notify.notified();
                                    tokio::pin!(notified);
                                    notified.as_mut().enable();
                                    match mcp_host_resolution(&inbox_handle, &inbox_mcp_host_exit).await? {
                                        Some(DoorbellOutcome::Failed(failure)) => {
                                            return Ok(Some(failure));
                                        }
                                        Some(DoorbellOutcome::RunEnded) => return Ok(None),
                                        Some(DoorbellOutcome::Delivered) => return Err(persistence()),
                                        None => {}
                                    }
                                    let revision = tokio::select! {
                                        changed = changes.changed() => {
                                            changed.map_err(|_| Error::AgentTooling {
                                                reason: AgentToolingRejection::StaleGrant,
                                            })?;
                                            observed = bus.pending_delivery_sequences(&recipient).await?;
                                            observed_mailboxes = bus.run_mailbox_revisions(&recipient).await?;
                                            *changes.borrow_and_update()
                                        }
                                        _ = poll.tick() => {
                                            bus.poll_pending_delivery(&recipient, &mut observed).await?;
                                            bus.poll_run_mailbox_revisions(&recipient, &mut observed_mailboxes).await?;
                                            continue;
                                        }
                                        changed = stopped.changed() => {
                                            changed.map_err(|_| Error::AgentTooling {
                                                reason: AgentToolingRejection::StaleGrant,
                                            })?;
                                            return Ok(None);
                                        }
                                        result = inbox_handle.terminal_waiter() => {
                                            result?;
                                            return terminal_inbox_failure(&inbox_handle, &inbox_mcp_host_exit).await;
                                        }
                                        _ = &mut notified => {
                                            match mcp_host_resolution(&inbox_handle, &inbox_mcp_host_exit).await? {
                                                Some(DoorbellOutcome::Failed(failure)) => {
                                                    return Ok(Some(failure));
                                                }
                                                Some(DoorbellOutcome::RunEnded) => return Ok(None),
                                                Some(DoorbellOutcome::Delivered) => {
                                                    return Err(persistence());
                                                }
                                                None => continue,
                                            }
                                        }
                                    };
                                    match send_inbox_doorbell_live(&inbox_handle, &inbox_mcp_host_exit, fence, revision).await? {
                                        DoorbellOutcome::Delivered => {}
                                        DoorbellOutcome::RunEnded => return Ok(None),
                                        DoorbellOutcome::Failed(failure) => return Ok(Some(failure)),
                                    }
                                }
                            }
                            .await;
                            let cleanup = finish_inbox_subscription(&bus, subscription.subscription_id);
                            match (delivery, cleanup) {
                                (Err(error), Err(cleanup_error)) => {
                                    eprintln!("agent inbox subscription cleanup failed: {cleanup_error}");
                                    Err(error)
                                }
                                (Err(error), Ok(())) => Err(error),
                                (Ok(Some(failure)), Err(error)) => {
                                    eprintln!("agent inbox subscription cleanup failed: {error}");
                                    Ok(Some(failure))
                                }
                                (Ok(Some(failure)), Ok(())) => Ok(Some(failure)),
                                (Ok(None), cleanup) => cleanup.map(|()| None),
                            }
                        }
                        .await;
                        match result {
                            Ok(Some(failure)) => InboxWorkerOutcome::Failed(failure),
                            Ok(None) => InboxWorkerOutcome::Finished,
                            Err(error)
                                if matches!(
                                    error.root_cause(),
                                    Error::AgentRun {
                                        reason: AgentRunError::RunnerLost { .. }
                                            | AgentRunError::StopUnconfirmed { .. },
                                    }
                                ) =>
                            {
                                InboxWorkerOutcome::TerminalError(error)
                            }
                            Err(error) => {
                                eprintln!("agent inbox worker stopped: {error}");
                                InboxWorkerOutcome::Failed(inbox_run_failure(&error))
                            }
                        }
                    }))
                } else {
                    None
                };
                if let (Some((mcp_grant, effective)), Some(host)) = (host_mcp, &self.mcp_host) {
                    let host = Arc::clone(host);
                    let mcp_handle = Arc::clone(&handle);
                    let mcp_host_exit = Arc::clone(&mcp_host_exit);
                    tokio::spawn(async move {
                        let result = async {
                            let Ok(fence) = RepositoryLeaseFence::new(mcp_grant.fence()) else {
                                let error = Error::AgentTooling {
                                    reason: AgentToolingRejection::StaleGrant,
                                };
                                retain_mcp_transport_cause(&mcp_host_exit, &error).await;
                                mcp_host_exit.mark_setup_failed();
                                return Err(error);
                            };
                            let channel = tokio::select! {
                                biased;
                                result = mcp_handle.terminal_waiter() => return result,
                                result = mcp_handle.open_host_mcp_channel(fence) => match result {
                                    Ok(channel) => channel,
                                    Err(error) => {
                                        retain_mcp_transport_cause(&mcp_host_exit, &error).await;
                                        mcp_host_exit.mark_setup_failed();
                                        return Err(error);
                                    }
                                },
                            };
                            let result = host
                                .serve(
                                    channel
                                        .report_relay_traffic(mcp_host_exit.relay_attached.clone()),
                                    mcp_grant,
                                    effective,
                                    Arc::clone(&mcp_host_exit.relay_closed),
                                )
                                .await;
                            if let Err(error) = &result {
                                retain_mcp_transport_cause(&mcp_host_exit, error).await;
                            }
                            if !relay_closed(&mcp_host_exit) {
                                mcp_host_exit.mark(false);
                            } else {
                                let grace = INBOX_OUTPUT_SETTLEMENT_TIMEOUT;
                                if let Ok(Err(error)) =
                                    tokio::time::timeout(grace, mcp_handle.terminal_waiter()).await
                                {
                                    eprintln!("agent MCP host terminal wait failed: {error}");
                                }
                                match mcp_handle.inspect_micro_vm().await {
                                    Ok(RunnerLiveness::Alive) => {
                                        mcp_host_exit.relay_closed.mark_guest_exit_missing();
                                        mcp_host_exit.mark(true)
                                    }
                                    Ok(liveness @ RunnerLiveness::Exited(_))
                                        if !matches!(
                                            liveness,
                                            RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                                                GuestExit::Code { code: SUCCESS_GUEST_EXIT_CODE }
                                            ))
                                        ) =>
                                    {
                                        mcp_host_exit.mark(true)
                                    }
                                    Ok(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                                        GuestExit::Code { code: SUCCESS_GUEST_EXIT_CODE },
                                    ))) => {}
                                    Ok(_) => mcp_host_exit.mark(false),
                                    Err(error) => {
                                        eprintln!("agent MCP host liveness failed: {error}");
                                        mcp_host_exit.mark(false);
                                    }
                                }
                            }
                            result
                        }
                        .await;
                        if let Err(error) = result {
                            retain_mcp_transport_cause(&mcp_host_exit, &error).await;
                            eprintln!("agent MCP host stopped: {error}");
                        }
                    });
                }
                let slot = Arc::new(OutputSlot {
                    value: AsyncMutex::new(None),
                    failure_output: AsyncMutex::new(None),
                    output_cause: AsyncMutex::new(None),
                    session: AsyncMutex::new(None),
                    artifact_root: self.history_root.clone(),
                    artifact_kind: format!(
                        "{RUN_OUTPUT_ARTIFACT_KIND}-{}",
                        running.run.attempt.value()
                    ),
                    artifact_id: AsyncMutex::new(None),
                    artifact_capacity: AtomicBool::new(false),
                    serial_artifact_kind: format!(
                        "{GUEST_SERIAL_ARTIFACT_KIND}-{}",
                        running.run.attempt.value()
                    ),
                    stderr_artifact_kind: format!(
                        "{CLI_STDERR_ARTIFACT_KIND}-{}",
                        running.run.attempt.value()
                    ),
                    transport_artifact_kind: format!(
                        "{RELAY_TRANSPORT_ARTIFACT_KIND}-{}",
                        running.run.attempt.value()
                    ),
                    output_cause_artifact_kind: format!(
                        "{GUEST_OUTPUT_CAUSE_ARTIFACT_KIND}-{}",
                        running.run.attempt.value()
                    ),
                    transport_cause,
                    stderr_tail,
                    limit_signals: AsyncMutex::new(None),
                    notify: Notify::new(),
                    consumed: AtomicBool::new(false),
                    finished: AtomicBool::new(false),
                    pending_inbox_failure_stop: AtomicBool::new(false),
                    stop_output: AtomicBool::new(false),
                    stop_output_notify: Notify::new(),
                });
                self.outputs.lock().await.insert(run_id, Arc::clone(&slot));
                let output_handle = Arc::clone(&handle);
                let terminal_slot = Arc::clone(&slot);
                let artifact_store = Arc::clone(&self.store);
                let diagnostic_signal = Arc::clone(&mcp_host_exit);
                #[cfg(feature = "test-support")]
                let output_before_finish = self.output_before_finish.clone();
                #[cfg(feature = "test-support")]
                let output_after_diagnostic = self.output_after_diagnostic.clone();
                tokio::spawn(async move {
                    let result = async {
                        let mut stream = output_handle.take_output().await?;
                        validate_runner_output_until_stop(
                            run_id,
                            &mut stream,
                            observe_cli_limits,
                            strict_cli_records,
                            slot.artifact_root.as_ref().map(|_| Arc::clone(&artifact_store)),
                            OutputStopSignals {
                                stop: Some((&slot.stop_output, &slot.stop_output_notify)),
                                await_on_interruption: true,
                                pending_inbox_failure: Some(&slot.pending_inbox_failure_stop),
                            },
                            OutputCapture {
                                stderr_tail: Some(slot.stderr_tail.as_ref()),
                                diagnostic_signal: Some(&diagnostic_signal),
                                #[cfg(feature = "test-support")]
                                diagnostic_gate: output_after_diagnostic.as_deref(),
                            },
                        )
                        .await
                    }
                    .await;
                    if let Ok((Ok(output), _, _, _)) = &result
                        && let Some(diagnostic) = last_turn_failed_message(output.text().as_str())
                    {
                        *diagnostic_signal.diagnostic.lock().await = Some(diagnostic);
                    }
                    diagnostic_signal.diagnostic_ready.store(true, Ordering::Release);
                    diagnostic_signal.diagnostic_notify.notify_waiters();
                    #[cfg(feature = "test-support")]
                    if let Some(gate) = output_before_finish {
                        gate.reached.notify_one();
                        gate.release.notified().await;
                    }
                    let terminal_limit = matches!(&result, Ok((_, _, Some(_), _)));
                    let (output, raw_cli_output) = match result {
                        Ok((output, observed, terminal, raw_cli_output)) => {
                            *slot.limit_signals.lock().await = Some((observed, terminal));
                            if let Ok(output) = &output
                                && output.terminal() == RunTerminal::Failed
                            {
                                *slot.failure_output.lock().await =
                                    Some(output.text().as_str().as_bytes().to_vec());
                            }
                            if let (Ok(output), Some(root)) = (&output, &slot.artifact_root)
                                && output.terminal() != RunTerminal::Failed
                            {
                                let persistence = async {
                                    let history = crate::agent_history::AgentHistoryService::new(
                                        Arc::clone(&artifact_store),
                                        root.clone(),
                                    );
                                    let kind = slot.artifact_kind.clone();
                                    let bytes = output.text().as_str().as_bytes().to_vec();
                                    let created_at_ms = now_ms()?;
                                    history
                                        .record_artifact(run_id, None, kind, bytes, created_at_ms)
                                        .await
                                }
                                .await;
                                match persistence {
                                    Ok(artifact) => {
                                        *slot.artifact_id.lock().await = Some(artifact.id);
                                    }
                                    Err(error) => {
                                        if matches!(
                                            error.root_cause(),
                                            Error::AgentHistory {
                                                reason: AgentHistoryRejection::ArtifactCapacity
                                            }
                                        ) {
                                            slot.artifact_capacity.store(true, Ordering::Release);
                                        }
                                        eprintln!("agent output artifact unavailable: {error}");
                                    }
                                }
                            }
                            (output, raw_cli_output)
                        }
                        Err(error) => (Err(error), None),
                    };
                    let reported_usage = match (&output, cli_session_context.as_ref()) {
                        (Ok(output), Some(Ok((tool, _)))) => match raw_cli_output.as_deref() {
                            Some(bytes) => agents::reported_usage_from_cli_output(*tool, bytes),
                            None if output.terminal() == RunTerminal::Failed => Ok(None),
                            None => Err(persistence()),
                        },
                        _ => Ok(None),
                    };
                    let output = match reported_usage {
                        Ok(Some(usage)) => {
                            artifact_store.record_agent_run_usage(run_id, usage).await.and(output)
                        }
                        Ok(None) => output,
                        Err(error) => Err(error),
                    };
                    if let Some(context) = cli_session_context {
                        let session = context.and_then(|(tool, model)| {
                            let output =
                                output.as_ref().map_err(|error| match error.root_cause() {
                                    Error::MicroVmRefused {
                                        reason: MicroVmRefusal::EgressSocketStalled,
                                        ..
                                    } => Error::MicroVmRefused {
                                        stage: MicroVmStage::Egress,
                                        reason: MicroVmRefusal::EgressSocketStalled,
                                    },
                                    cause => cause.clone(),
                                })?;
                            let bytes = raw_cli_output.as_deref().ok_or_else(persistence)?;
                            if terminal_limit {
                                agents::limited_session_from_cli_output(tool, &model, bytes)
                                    .map(Some)
                            } else if output.terminal() == RunTerminal::Completed {
                                agents::completed_session_from_cli_output(tool, &model, bytes)
                                    .map(Some)
                            } else {
                                Ok(None)
                            }
                        });
                        *slot.session.lock().await = Some(session);
                    }
                    *slot.output_cause.lock().await =
                        output.as_ref().err().map(|error| error.to_string().into_bytes());
                    *slot.value.lock().await = Some(output);
                    slot.finished.store(true, Ordering::Release);
                    slot.notify.notify_waiters();
                });
                self.live.lock().await.insert(
                    run_id,
                    LiveRun {
                        handle: Arc::clone(&handle),
                        runner: Arc::clone(&runner),
                        lifecycle: Arc::clone(&lifecycle),
                        output_slot: Arc::clone(&terminal_slot),
                        permit,
                        repository_id: running.run.repository_id.clone(),
                        kind: running.run.kind,
                        required_isolation: running.run.required_isolation,
                        repository_path,
                        account_lease,
                        account_package,
                        subscription_cli,
                    },
                );
                let live = Arc::clone(&self.live);
                let lifecycle = Arc::clone(&lifecycle);
                let store = Arc::clone(&self.store);
                let queue_notify = Arc::clone(&self.queue_notify);
                let services = self.clone();
                let terminal = handle.terminal_waiter();
                tokio::spawn(async move {
                    tokio::pin!(terminal);
                    let (mut terminal_result, task_result) = if let Some(mut inbox_task) =
                        inbox_task
                    {
                        tokio::select! {
                            biased;
                            result = &mut inbox_task => {
                                if matches!(&result, Ok(InboxWorkerOutcome::Failed(_) | InboxWorkerOutcome::TerminalError(_)) | Err(_)) {
                                    (Ok(()), result)
                                } else {
                                    (terminal.await, result)
                                }
                            }
                            result = &mut terminal => (result, inbox_task.await),
                        }
                    } else {
                        (terminal.await, Ok(InboxWorkerOutcome::Finished))
                    };
                    let inbox_failure = match task_result {
                        Ok(InboxWorkerOutcome::Finished) => None,
                        Ok(InboxWorkerOutcome::Failed(failure)) => Some(failure),
                        Ok(InboxWorkerOutcome::TerminalError(error)) => {
                            terminal_result = Err(error);
                            None
                        }
                        Err(error) => {
                            eprintln!("agent inbox worker failed: {error}");
                            Some(RunFailure::Persistence)
                        }
                    };
                    let recovery_failure = match inbox_failure.as_ref() {
                        Some(failure) => failure.clone(),
                        None => RunFailure::Persistence,
                    };
                    let mut entries = live.lock().await;
                    let Some(entry) = entries.get_mut(&run_id) else {
                        return;
                    };
                    let terminal_confirmed = terminal_result.is_ok() || inbox_failure.is_some();
                    if terminal_confirmed && inbox_failure.is_none() {
                        loop {
                            let notified = terminal_slot.notify.notified();
                            tokio::pin!(notified);
                            notified.as_mut().enable();
                            if terminal_slot.finished.load(Ordering::Acquire) {
                                break;
                            }
                            notified.await;
                        }
                    }
                    let signals = if terminal_result.is_ok() && entry.account_lease.is_some() {
                        terminal_slot.limit_signals.lock().await.take()
                    } else {
                        None
                    };
                    let (observed_signal, terminal_signal) = signals.unzip();
                    let (observed_signal, terminal_signal) =
                        (observed_signal.flatten(), terminal_signal.flatten());
                    let current = match store.get_agent_run(run_id).await {
                        Ok(current) => current,
                        Err(error) => {
                            eprintln!("agent run settlement read failed: {error}");
                            if terminal_confirmed {
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                            return;
                        }
                    };
                    if current.run.state != RunState::Running {
                        if terminal_confirmed {
                            services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                        }
                        return;
                    }
                    let now = match now_ms() {
                        Ok(now) => now.max(current.run.updated_at_ms),
                        Err(error) => {
                            eprintln!("agent run settlement clock failed: {error}");
                            if terminal_confirmed {
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                            return;
                        }
                    };
                    let limit_failure = if inbox_failure.is_none()
                        && terminal_signal.is_some()
                        && terminal_result.is_ok()
                    {
                        match entry.runner.inspect(entry.handle.as_ref()).await {
                            Ok(RunnerLiveness::Exited(RunnerExitEvidence::Process(
                                WorkerOutcome::Exited { code },
                            ))) => code != SUCCESS_PROCESS_EXIT_CODE,
                            Ok(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                                GuestExit::Code { code },
                            ))) => code != SUCCESS_GUEST_EXIT_CODE,
                            Ok(_) => false,
                            Err(error) => {
                                eprintln!("agent run limit outcome inspection failed: {error}");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                                return;
                            }
                        }
                    } else {
                        false
                    };
                    if let Some(signal) =
                        terminal_signal.as_ref().filter(|_| limit_failure).cloned()
                    {
                        match lifecycle
                            .stop(
                                run_id,
                                current.run.revision,
                                entry.permit.as_ref(),
                                entry.handle.as_ref(),
                            )
                            .await
                        {
                            Ok(stop) if stop.confirmed() => {}
                            Ok(_) => {
                                eprintln!("agent run limit stop unconfirmed");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                                return;
                            }
                            Err(error) => {
                                eprintln!("agent run limit stop failed: {error}");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                                return;
                            }
                        };
                        let Some(package) = entry.account_package.as_ref() else {
                            eprintln!("agent run limit package missing");
                            if let Err(error) = retire_limit_error(
                                &services,
                                &mut entries,
                                &current,
                                RunFailure::Admission,
                            )
                            .await
                            {
                                eprintln!("agent run limit retirement failed: {error}");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                            return;
                        };
                        let at_cap = current.run.attempt.value() >= MAX_LIMIT_ATTEMPTS;
                        let resume_session = if entry.subscription_cli {
                            terminal_slot
                                .session
                                .lock()
                                .await
                                .take()
                                .ok_or_else(persistence)
                                .and_then(|session| {
                                    session.and_then(|session| session.ok_or_else(persistence))
                                })
                                .map(Some)
                        } else {
                            Ok(None)
                        };
                        let Some(lease) = entry.account_lease.as_mut() else {
                            eprintln!("agent run limit lease missing");
                            if let Err(error) = retire_limit_error(
                                &services,
                                &mut entries,
                                &current,
                                RunFailure::Admission,
                            )
                            .await
                            {
                                eprintln!("agent run limit retirement failed: {error}");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                            return;
                        };
                        #[cfg(feature = "test-support")]
                        if let Some(gate) = &services.before_limit_pool {
                            gate.reached.notify_one();
                            gate.release.notified().await;
                        }
                        let admission = match lease.limited(package, &signal) {
                            Ok(admission) => admission,
                            Err(Error::AgentRun { reason: AgentRunError::PoolCooling }) => {
                                PoolAdmission::Queued
                            }
                            Err(error) => {
                                eprintln!("model account limit settlement failed: {error}");
                                if let Err(release_error) = retire_limit_error(
                                    &services,
                                    &mut entries,
                                    &current,
                                    RunFailure::Admission,
                                )
                                .await
                                {
                                    eprintln!("agent run limit retirement failed: {release_error}");
                                    services
                                        .hand_off_terminal_recovery(run_id, recovery_failure)
                                        .await;
                                }
                                return;
                            }
                        };
                        if matches!(admission, PoolAdmission::Queued) {
                            entry.account_lease = None;
                        }
                        let resume_session = match resume_session {
                            Ok(session) => session,
                            Err(error) => {
                                eprintln!("agent run limit session extraction failed: {error}");
                                if let Err(retire_error) = retire_limit_error(
                                    &services,
                                    &mut entries,
                                    &current,
                                    RunFailure::Admission,
                                )
                                .await
                                {
                                    eprintln!("agent run limit retirement failed: {retire_error}");
                                    services
                                        .hand_off_terminal_recovery(run_id, recovery_failure)
                                        .await;
                                }
                                return;
                            }
                        };
                        let waiting_reset = if matches!(admission, PoolAdmission::Queued) {
                            services.current_account_pool().and_then(|pool| {
                                pool.ok_or_else(persistence)?.earliest_reset(package)
                            })
                        } else {
                            Ok(None)
                        };
                        let transition = match (waiting_reset, resume_session) {
                            (Err(error), _) => {
                                eprintln!("agent run wait reset lookup failed: {error}");
                                RunTransition::Failed(RunFailure::Admission)
                            }
                            _ if at_cap => {
                                RunTransition::Failed(RunFailure::LimitAttemptsExhausted)
                            }
                            (Ok(Some(reset)), Some(session)) => RunTransition::WaitForAccount {
                                reset_at_ms: reset.at_ms(),
                                session_id: session,
                            },
                            (_, session_id) => RunTransition::RetryAfterLimit { session_id },
                        };
                        let waiting = matches!(transition, RunTransition::WaitForAccount { .. });
                        let terminal_limit = matches!(transition, RunTransition::Failed(_));
                        let transition_result = match transition {
                            RunTransition::Failed(failure) => {
                                match services.stop_terminal_guest(&current, entry).await {
                                    Ok(_) => {
                                        services
                                            .retry_terminal_failure_transition(
                                                &current, entry, failure,
                                            )
                                            .await
                                    }
                                    Err(error) => Err(error),
                                }
                            }
                            transition => {
                                services.retry_terminal_transition(&current, transition).await
                            }
                        };
                        if let Err(error) = transition_result {
                            eprintln!("agent run limit transition failed: {error}");
                            let mut retired = false;
                            for attempt in 0..TERMINAL_TRANSITION_RETRIES {
                                match retire_limit_error(
                                    &services,
                                    &mut entries,
                                    &current,
                                    RunFailure::Persistence,
                                )
                                .await
                                {
                                    Ok(()) => {
                                        retired = true;
                                        break;
                                    }
                                    Err(retire_error) => {
                                        eprintln!(
                                            "agent run limit retirement failed: {retire_error}"
                                        );
                                        if attempt + 1 < TERMINAL_TRANSITION_RETRIES {
                                            tokio::time::sleep(TERMINAL_TRANSITION_BACKOFF).await;
                                        }
                                    }
                                }
                            }
                            if !retired {
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                            return;
                        }
                        services.outputs.lock().await.remove(&run_id);
                        if terminal_limit {
                            if let Some(lease) = entry.account_lease.as_mut()
                                && let Err(error) = lease.release()
                            {
                                eprintln!("model account limit lease release failed: {error}");
                            }
                            entry.account_lease = None;
                            let record = match store.get_agent_run(run_id).await {
                                Ok(record) => record,
                                Err(error) => {
                                    eprintln!("agent run limit failure read failed: {error}");
                                    entries.remove(&run_id);
                                    queue_notify.notify_one();
                                    return;
                                }
                            };
                            if let Err(error) =
                                cleanup_live(lifecycle.as_ref(), entry, &record).await
                            {
                                eprintln!("agent run limit cleanup failed: {error}");
                            }
                            entries.remove(&run_id);
                            #[cfg(feature = "test-support")]
                            services.state_notify.notify_waiters();
                            queue_notify.notify_one();
                            return;
                        }
                        let fallback = match admission {
                            PoolAdmission::Leased(_) => entry.account_lease.take(),
                            PoolAdmission::Queued => {
                                entry.account_lease = None;
                                None
                            }
                        };
                        entries.remove(&run_id);
                        drop(entries);
                        if waiting {
                            queue_notify.notify_one();
                            return;
                        }
                        if let Some(lease) = fallback
                            && let Err(error) = services.dispatch_fallback(run_id, lease).await
                        {
                            eprintln!("agent run fallback dispatch failed: {error}");
                        }
                        queue_notify.notify_one();
                        return;
                    }
                    if let Some(signal) = observed_signal
                        && let (Some(package), Some(lease)) =
                            (entry.account_package.as_ref(), entry.account_lease.as_mut())
                    {
                        match lease.limited(package, &signal) {
                            Ok(PoolAdmission::Leased(_)) => {
                                if let Err(error) = lease.release() {
                                    eprintln!("model account cooling release failed: {error}");
                                    services
                                        .hand_off_terminal_recovery(run_id, recovery_failure)
                                        .await;
                                    return;
                                }
                            }
                            Ok(PoolAdmission::Queued)
                            | Err(Error::AgentRun { reason: AgentRunError::PoolCooling }) => {}
                            Err(error) => {
                                eprintln!("model account cooling failed: {error}");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                                return;
                            }
                        }
                        entry.account_lease = None;
                    }
                    let idle_session = if entry.subscription_cli
                        && services.bus.is_some()
                        && inbox_failure.is_none()
                        && terminal_result.is_ok()
                        && terminal_signal.is_none()
                    {
                        #[cfg(feature = "test-support")]
                        if let Some(gate) = &services.terminal_before_session {
                            gate.reached.notify_one();
                            gate.release.notified().await;
                        }
                        terminal_slot
                            .session
                            .lock()
                            .await
                            .take()
                            .ok_or_else(persistence)
                            .and_then(|session| session)
                    } else {
                        Ok(None)
                    };
                    let retry_completed_settlement = terminal_confirmed
                        && inbox_failure.is_none()
                        && matches!(&idle_session, Ok(None));
                    let settled = if let Some(failure) = inbox_failure {
                        services.fail_running_inbox_delivery(&current, entry, failure).await
                    } else {
                        match idle_session {
                            Ok(Some(session_id)) => {
                                match lifecycle
                                    .stop(
                                        run_id,
                                        current.run.revision,
                                        entry.permit.as_ref(),
                                        entry.handle.as_ref(),
                                    )
                                    .await
                                {
                                    Ok(report)
                                        if report.confirmed()
                                            && matches!(
                                                report.verdict(),
                                                RunnerStopVerdict::Exited(
                                                    RunnerExitEvidence::MicroVm(
                                                        GuestExit::Refused {
                                                            reason:
                                                                MicroVmRefusal::EgressSocketStalled,
                                                        }
                                                    )
                                                )
                                            ) =>
                                    {
                                        match services
                                            .terminal_failure_transition(
                                                &current,
                                                entry,
                                                RunFailure::EgressSocketStalled,
                                            )
                                            .await
                                        {
                                            Ok(_) => store.get_agent_run(run_id).await,
                                            Err(error) => Err(error),
                                        }
                                    }
                                    Ok(report)
                                        if report.confirmed()
                                            && matches!(
                                                report.verdict(),
                                                RunnerStopVerdict::Exited(
                                                    RunnerExitEvidence::MicroVm(GuestExit::Code {
                                                        code: SUCCESS_GUEST_EXIT_CODE
                                                    })
                                                )
                                            ) =>
                                    {
                                        services.paused_proofs.lock().await.insert(run_id, report);
                                        match services
                                            .terminal_transition(
                                                &current,
                                                RunTransition::Idle { session_id },
                                            )
                                            .await
                                        {
                                            Ok(_) => store.get_agent_run(run_id).await,
                                            Err(error) => {
                                                services.paused_proofs.lock().await.remove(&run_id);
                                                Err(error)
                                            }
                                        }
                                    }
                                    Ok(report) if report.confirmed() => match report.verdict() {
                                        RunnerStopVerdict::Exited(exit) => {
                                            match services
                                                .terminal_failure_transition(
                                                    &current,
                                                    entry,
                                                    exit.run_failure(),
                                                )
                                                .await
                                            {
                                                Ok(_) => store.get_agent_run(run_id).await,
                                                Err(error) => Err(error),
                                            }
                                        }
                                        _ => Err(run_error(AgentRunError::StopUnconfirmed {
                                            run_id: run_id.to_hex(),
                                        })),
                                    },
                                    Ok(_) => Err(run_error(AgentRunError::StopUnconfirmed {
                                        run_id: run_id.to_hex(),
                                    })),
                                    Err(error) => Err(error),
                                }
                            }
                            Err(error) => {
                                eprintln!("agent run session unavailable: {error}");
                                let failure = match error.root_cause() {
                                    Error::AgentRun {
                                        reason: AgentRunError::OutputInvalid { cause, .. },
                                    } => RunFailure::OutputInvalid { cause: cause.clone() },
                                    Error::MicroVmRefused {
                                        reason: MicroVmRefusal::UserLayerBaseIncompatible,
                                        ..
                                    } => RunFailure::UserLayerBaseIncompatible,
                                    Error::MicroVmRefused {
                                        reason: MicroVmRefusal::EgressSocketStalled,
                                        ..
                                    } => RunFailure::EgressSocketStalled,
                                    _ => RunFailure::SessionUnavailable,
                                };
                                match services.stop_terminal_guest(&current, entry).await {
                                    Ok(_) => match services
                                        .terminal_failure_transition(&current, entry, failure)
                                        .await
                                    {
                                        Ok(_) => store.get_agent_run(run_id).await,
                                        Err(error) => Err(error),
                                    },
                                    Err(error) => Err(error),
                                }
                            }
                            Ok(None) => match terminal_result {
                                Ok(()) => services.settle_terminal(&current, entry, now).await,
                                Err(error) => {
                                    eprintln!("agent run terminal observation failed: {error}");
                                    let blocked = lifecycle
                                        .block_terminal_observation(
                                            run_id,
                                            current.run.revision,
                                            entry.permit.as_ref(),
                                            entry.handle.as_ref(),
                                            now,
                                        )
                                        .await;
                                    services.settlement_notify.notify_waiters();
                                    blocked
                                }
                            },
                        }
                    };
                    match settled {
                        Ok(settled)
                            if settled.run.state == RunState::Idle
                                && settled.resume_session_id.is_some() =>
                        {
                            if let Some(lease) = entry.account_lease.as_mut()
                                && let Err(error) = lease.release()
                            {
                                eprintln!("model account lease release failed: {error}");
                            }
                            entries.remove(&run_id);
                            queue_notify.notify_one();
                            drop(entries);
                            services.spawn_idle_wake(run_id);
                        }
                        Ok(settled)
                            if matches!(
                                settled.run.state,
                                RunState::Completed | RunState::Failed | RunState::Cancelled
                            ) =>
                        {
                            #[cfg(feature = "test-support")]
                            services.state_notify.notify_waiters();
                            if let Some(lease) = entry.account_lease.as_mut()
                                && let Err(error) = services.complete_account_lease(lease)
                            {
                                eprintln!("model account lease settlement failed: {error}");
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                                return;
                            }
                            entry.account_lease = None;
                            match cleanup_live(lifecycle.as_ref(), entry, &settled).await {
                                Ok(cleaned) => {
                                    #[cfg(not(feature = "test-support"))]
                                    let _ = cleaned;
                                    #[cfg(feature = "test-support")]
                                    if cleaned.run.kind == RunKind::Author
                                        && cleaned.run.state == RunState::Completed
                                        && cleaned.run.disposition
                                            == WorktreeDisposition::CleanRemovable
                                    {
                                        let ordinal = services
                                            .author_transition_count
                                            .fetch_add(1, Ordering::SeqCst)
                                            + 1;
                                        if let Some((target, gate)) =
                                            &services.after_author_transition
                                            && ordinal == *target
                                        {
                                            gate.reached.notify_one();
                                            gate.release.notified().await;
                                        }
                                    }
                                    if settled.run.kind == RunKind::Author
                                        && let Err(error) =
                                            services.cleanup_abandoned_author(run_id).await
                                    {
                                        eprintln!("abandoned author cleanup failed: {error}");
                                    }
                                    entries.remove(&run_id);
                                    services.settlement_notify.notify_waiters();
                                    #[cfg(feature = "test-support")]
                                    services.state_notify.notify_waiters();
                                    queue_notify.notify_one();
                                }
                                Err(error) => {
                                    eprintln!("agent run cleanup failed: {error}");
                                    services
                                        .hand_off_terminal_recovery(run_id, recovery_failure)
                                        .await;
                                }
                            }
                        }
                        Ok(settled) => {
                            eprintln!("agent run {run_id} retained in {:?}", settled.run.state);
                            if terminal_confirmed {
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                        }
                        Err(error) => {
                            eprintln!("agent run settlement failed: {error}");
                            if terminal_confirmed {
                                if retry_completed_settlement {
                                    services
                                        .pending_terminal_settlements
                                        .lock()
                                        .await
                                        .insert(run_id);
                                }
                                services.hand_off_terminal_recovery(run_id, recovery_failure).await;
                            }
                        }
                    }
                });
                #[cfg(feature = "test-support")]
                self.state_notify.notify_waiters();
                Ok(running.run)
            }
            Err(error) => {
                if matches!(
                    &error,
                    Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } }
                ) && let Some(mut lease) = account_lease
                {
                    lease.preserve_for_recovery()?;
                }
                if !matches!(
                    &error,
                    Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } }
                ) {
                    self.store.release_agent_run_pending_output(run_id).await?;
                }
                let current = self.store.get_agent_run(run_id).await?;
                let transition = launch_error_transition(&error);
                if current.run.state == RunState::Preparing {
                    transition_record_async(self.store.as_ref(), &current, transition).await?;
                    #[cfg(feature = "test-support")]
                    self.state_notify.notify_waiters();
                }
                Err(error)
            }
        }
    }

    async fn guest_mcp_admission(
        &self,
        run: GuestMcpRun,
        repository_identity: &str,
        repository_path: &str,
        run_worktree_path: &Path,
        fence: u64,
        max_runtime: std::time::Duration,
    ) -> Result<Option<GuestMcpAdmission>> {
        let GuestMcpRun { run_id, run_kind } = run;
        let activations = list_server_activations(self.store.as_ref(), repository_identity)
            .await?
            .into_iter()
            .filter(|activation| activation.active())
            .collect::<Vec<_>>();
        if activations.is_empty() && (self.mcp_host.is_none() || run_kind == RunKind::LocalTask) {
            return Ok(None);
        }
        let role = match run_kind {
            RunKind::LocalTask | RunKind::UserLayerBuild => {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
            }
            RunKind::Author => AgentRole::Author,
            RunKind::Reviewer => AgentRole::Reviewer,
            RunKind::Conflict => AgentRole::Conflict,
        };
        let branch_name = match current_worktree_branch(repository_path)
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?
        {
            WorktreeBranch::Named(name) => Some(name),
            WorktreeBranch::Detached => None,
        };
        let layers = self.store.list_repository_configurations(repository_identity).await?;
        let worktree_identity = repository_identity_from_directory(Path::new(repository_path))?;
        let effective = resolve_configuration(
            &layers,
            &ResolutionContext {
                branch_name,
                worktree_identity: Some(worktree_identity.as_str().to_owned()),
            },
        )
        .map_err(|_| Error::AgentTooling {
            reason: AgentToolingRejection::ServerActivationRejected,
        })?;
        validate_active_server_definitions(&effective, &activations, run_worktree_path)?;
        let configuration_digest = effective_configuration_digest(&effective)?;
        let mut approved_tools = matching_tool_approvals(
            self.store.as_ref(),
            run_id,
            repository_identity,
            &configuration_digest,
        )
        .await?;
        let template = RoleToolTemplate::new(role);
        approved_tools.retain(|tool| template.tools().contains(tool));
        if approved_tools.is_empty() && self.mcp_host.is_none() {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        let runtime_ms = i64::try_from(max_runtime.as_millis())
            .map_err(|_| Error::invalid_agent_run(InvalidRequestSite::GuestMcpRuntimeOverflow))?;
        let expires_at_ms = now_ms()?.checked_add(runtime_ms).ok_or_else(|| {
            Error::invalid_agent_run(InvalidRequestSite::GuestMcpGrantExpiryOverflow)
        })?;
        let grant =
            RunToolGrant::new(run_id, fence, configuration_digest, approved_tools, expires_at_ms)
                .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })?;
        if let Some(host) = &self.mcp_host {
            host.register(grant.clone(), role, repository_identity.to_owned(), effective.clone())
                .await?;
        }
        Ok(Some(GuestMcpAdmission { effective, activations, grant }))
    }

    #[cfg(feature = "test-support")]
    pub async fn guest_mcp_admission_for_test(
        &self,
        run: GuestMcpRun,
        repository_identity: &str,
        source_path: &str,
        run_worktree_path: &Path,
        fence: u64,
        max_runtime: std::time::Duration,
    ) -> Result<Option<GuestMcpAdmission>> {
        self.guest_mcp_admission(
            run,
            repository_identity,
            source_path,
            run_worktree_path,
            fence,
            max_runtime,
        )
        .await
    }

    async fn start_prepared(
        &self,
        lifecycle: Arc<RunLifecycle>,
        prepared: AgentRunRecord,
        grant: RunGrant,
        mut launch: agents::RunLaunch,
        account_lease: Option<agents::AccountLease>,
        lane_launch: Option<LaneLaunch>,
    ) -> Result<(
        AgentRunRecord,
        RunHandle,
        Option<(RunToolGrant, EffectiveConfiguration)>,
        Arc<RepositoryLocalLeasePermit>,
    )> {
        let RunGrant { mut permit, admission, repository_path, owner } = grant;
        let run_id = prepared.run.run_id;
        let egress_account_id = match account_lease.as_ref() {
            Some(lease) => {
                let pool = self.current_account_pool()?.ok_or_else(persistence)?;
                Some(pool.leased_account(lease)?.credential_id)
            }
            None => None,
        };
        let needs_position = prepared.run.worktree_id.is_none();
        let prepared = if prepared.run.worktree_id.is_some() {
            prepared
        } else {
            Box::pin(lifecycle.create_worktree(
                run_id,
                prepared.run.revision,
                RepositoryLeaseScope { repository_path: &repository_path, permit: &permit },
                WorktreeId::generate()?,
                now_ms()?.max(prepared.run.updated_at_ms),
            ))
            .await?
        };
        Arc::get_mut(&mut permit)
            .ok_or(Error::RepositoryLeaseStateUnavailable)?
            .release_checkout_coordination()
            .map_err(|error| map_lease_error(&admission, error))?;
        let identity = AgentWorktreeIdentity {
            repository_id: prepared.run.repository_id.clone(),
            worktree_id: prepared.run.worktree_id.ok_or_else(persistence)?,
            canonical_path: PathBuf::from(
                prepared.run.worktree_path.as_deref().ok_or_else(persistence)?,
            ),
            admin_identity: prepared.worktree_admin_identity.clone().ok_or_else(persistence)?,
        };
        if needs_position && prepared.run.kind == RunKind::Author {
            prepare_author_worktree(&repository_path, &identity, &prepared.task_ref, &GitAuthor)?;
        }
        if needs_position && prepared.run.kind == RunKind::Reviewer {
            prepare_reviewer_worktree(&repository_path, &identity, &prepared.task_ref, &GitAuthor)?;
        }
        let (_, inspected_directory) = inspect_agent_worktree_pinned(&repository_path, &identity)
            .map_err(|_| {
            run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
        })?;
        let directory = WorktreeDirectoryIdentity::from_open_directory(inspected_directory)
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?;
        let worktree_path = identity
            .canonical_path
            .to_str()
            .ok_or_else(|| run_error(AgentRunError::EnvironmentRepositoryUnavailable))?;
        let head = git_engine::get_repository_status(worktree_path)?.head_sha;
        #[cfg(feature = "test-support")]
        let override_plan = self.environment_plan_override.as_ref();
        #[cfg(not(feature = "test-support"))]
        let override_plan: Option<&(
            crate::agent_environment::AgentEnvironmentPlan,
            PathBuf,
        )> = None;
        let data_dir = match override_plan {
            Some((_, path)) => path.clone(),
            None => self
                .history_root
                .clone()
                .ok_or(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })?,
        };
        let plan = match (head.as_deref(), override_plan) {
            (Some(_), Some((plan, _))) => Some(plan.clone()),
            (Some(head), None) => runtime_environment_plan(
                worktree_path,
                head,
                &prepared.run.repository_id,
                &data_dir,
            )?,
            (None, _) => None,
        };
        let environment = plan
            .map(|plan| -> Result<AgentEnvironmentRun> {
                let cache = store::AgentEnvironmentCache::open(&data_dir)?;
                let staged_inputs = if plan.config.setup.commands.is_empty() {
                    None
                } else {
                    Some(stage_agent_environment(
                        worktree_path,
                        head.as_deref().ok_or_else(|| {
                            run_error(AgentRunError::EnvironmentRepositoryUnavailable)
                        })?,
                        &plan,
                    )?)
                };
                Ok(AgentEnvironmentRun {
                    snapshot_key: plan.snapshot_key,
                    setup: plan
                        .config
                        .setup
                        .commands
                        .into_iter()
                        .map(|command| AgentEnvironmentCommand {
                            executable: command.executable,
                            args: command.args,
                        })
                        .collect(),
                    setup_network: plan.config.setup.network.allow,
                    agent_network: plan.config.network.agent,
                    toolchain_layers: plan.config.toolchain_layers,
                    cli_layers: plan.cli_layers,
                    prepared_key: plan.prepared_key,
                    cache: Arc::new(cache),
                    staged_inputs,
                })
            })
            .transpose()?;
        let restored_environment_key = match environment.as_ref() {
            Some(environment) if prepared.run.required_isolation == IsolationClass::MicroVm => {
                let capacity =
                    crate::agent_run_microvm::configured_resource_limits()?.scratch_bytes();
                let key =
                    AgentEnvironmentRun::scratch_snapshot_key(&environment.snapshot_key, capacity);
                environment.cache.select_setup_snapshot(&key)?
            }
            _ => None,
        };
        if let agents::RunLaunch::HostProcess(host) = &mut launch {
            host.profile = Arc::new(
                host.profile.as_ref().clone().with_working_directory(directory.directory()),
            );
        }
        let common_directory = File::from(
            open(
                admission.common(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?,
        );
        if !admission
            .metadata()
            .matches_common_directory(&common_directory)
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?
        {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        let repository_identity = repository_identity_from_directory(admission.common())?;
        let authority = Arc::new(RunWorktreeAuthority {
            scope: Arc::clone(&self.scope),
            admission: Arc::clone(&admission),
            identity: identity.clone(),
            common_directory,
            checkout_directory: directory.directory(),
        });
        let worktree_handle = self
            .leases
            .register_worktree(authority)
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?;
        let guest_mcp = if prepared.run.required_isolation == IsolationClass::MicroVm
            || prepared.run.kind == RunKind::LocalTask
        {
            Box::pin(self.guest_mcp_admission(
                GuestMcpRun { run_id, run_kind: prepared.run.kind },
                repository_identity.as_str(),
                &repository_path,
                &identity.canonical_path,
                permit.grant().record().fence().get(),
                launch.limits().max_runtime,
            ))
            .await?
        } else {
            None
        };
        let host_mcp = guest_mcp
            .as_ref()
            .map(|admission| (admission.grant.clone(), admission.effective.clone()));
        let context = RunContext {
            run_id,
            attempt: prepared.run.attempt,
            account_lease,
            egress_account_id,
            worktree: identity,
            required_isolation: prepared.run.required_isolation,
            lease_fence: permit.grant().record().fence(),
            launch_fence: Arc::new(LocalRunStartFence {
                permit: Arc::clone(&permit),
                admission: Arc::clone(&admission),
            }),
            repository_path,
            worktree_handle,
            owner,
            task: prepared.task_ref.clone(),
            input: prepared.input.clone().ok_or_else(|| {
                run_error(AgentRunError::InputUnavailable { run_id: run_id.to_hex() })
            })?,
            timing: self.current_launch()?.timing(),
            launch,
            lane_launch,
            guest_mcp,
            environment,
            restored_environment_key,
        };
        let (record, handle) = Box::pin(lifecycle.start(
            run_id,
            prepared.run.revision,
            &permit,
            context,
            now_ms()?.max(prepared.run.updated_at_ms),
        ))
        .await?;
        Ok((record, handle, host_mcp, permit))
    }

    pub async fn get(&self, run_id: AgentRunId) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        self.reconcile_idle_flow_run(record).await
    }

    pub async fn rerun_request(&self, run_id: AgentRunId) -> Result<AgentRunRequest> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if !matches!(record.run.state, RunState::Completed | RunState::Failed | RunState::Cancelled)
        {
            return Err(invalid_transition(record.run.state, RunState::Queued));
        }
        if self.store.get_flow_execution_for_run(run_id.to_hex()).await?.is_some() {
            return Err(Error::invalid_agent_run(InvalidRequestSite::FlowOwnedRerun));
        }
        let (Some(input), Some(repository_path)) = (record.input, record.source_worktree_path)
        else {
            return Err(run_error(AgentRunError::InputUnavailable { run_id: run_id.to_hex() }));
        };
        let input = self.pin_run_cli(record.run.kind, input)?;
        AgentRunRequest::new(
            AgentRunId::generate()?,
            repository_path,
            record.run.kind,
            record.task_ref,
            record.run.required_isolation,
            input,
        )?
        .with_origin(record.run.display_name, record.run.provider, record.run.ticket_ref)
    }

    pub(crate) async fn settle_flow_local_tasks(
        &self,
        execution: &shared_types::flow::FlowExecution,
    ) -> Result<()> {
        if !crate::flow_execution::local_tasks_ended(execution)? {
            return Ok(());
        }
        let current = self.store.get_flow_execution(execution.id.clone()).await?;
        if current.revision != execution.revision {
            return Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged });
        }
        for node in &current.nodes {
            for id in node.run_ids() {
                let run_id = AgentRunId::try_from(id.clone())?;
                let record = match self.store.get_agent_run(run_id).await {
                    Ok(record) => record,
                    Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => continue,
                    Err(error) => return Err(error),
                };
                self.settle_idle_flow_run(record, &current).await?;
            }
        }
        Ok(())
    }

    fn idle_flow_candidate(&self, record: &AgentRunRecord) -> Result<bool> {
        Ok(record.run.kind == RunKind::LocalTask
            && record.run.state == RunState::Idle
            && record.owner_instance_id.is_none()
            && self.permits_run(record.run.run_id)?
            && self.in_reconciliation_scope(record))
    }

    async fn reconcile_idle_flow_run(&self, record: AgentRunRecord) -> Result<AgentRun> {
        if !self.idle_flow_candidate(&record)? {
            return Ok(record.run);
        }
        let Some(parent) =
            self.store.get_flow_execution_for_run(record.run.run_id.to_hex()).await?
        else {
            return Ok(record.run);
        };
        let Some(_driver) = self.store.try_lock_flow_execution_driver(&parent.id)? else {
            return Ok(record.run);
        };
        let parent = self.store.get_flow_execution(parent.id).await?;
        self.settle_idle_flow_run(record, &parent).await
    }

    async fn settle_idle_flow_run(
        &self,
        record: AgentRunRecord,
        parent: &shared_types::flow::FlowExecution,
    ) -> Result<AgentRun> {
        if !self.idle_flow_candidate(&record)? || !crate::flow_execution::local_tasks_ended(parent)?
        {
            return Ok(record.run);
        }
        let live = self.live.lock().await;
        let current = self.store.get_agent_run(record.run.run_id).await?;
        if !self.idle_flow_candidate(&current)? || live.contains_key(&current.run.run_id) {
            return Ok(current.run);
        }
        let owner = self.store.get_flow_execution_for_run(current.run.run_id.to_hex()).await?;
        if owner.as_ref().is_none_or(|owner| owner.id != parent.id) {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::RunRequestMismatch,
            }));
        }
        let result = self.terminal_transition(&current, RunTransition::ParentFlowEnded).await;
        drop(live);
        match result {
            Ok(run) => {
                self.queue_notify.notify_one();
                Ok(run)
            }
            Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {
                Ok(self.store.get_agent_run(current.run.run_id).await?.run)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn wait_for_author_settlement(&self, run_id: AgentRunId) -> Result<()> {
        #[cfg(feature = "test-support")]
        self.author_settlement_waits.send_modify(|waits| waits.push(run_id));
        loop {
            let notified = self.settlement_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.live.lock().await.contains_key(&run_id) {
                return Ok(());
            }
            if self.terminal_recovery.lock().await.contains_key(&run_id) {
                return Err(run_error(AgentRunError::StopUnconfirmed { run_id: run_id.to_hex() }));
            }
            notified.await;
        }
    }

    pub async fn detail(
        &self,
        run_id: AgentRunId,
        after_step_sequence: Option<u64>,
        after_artifact_id: Option<String>,
        limit: u32,
    ) -> Result<AgentRunDetail> {
        self.get(run_id).await?;
        let mut detail = self
            .store
            .get_agent_run_detail(run_id, after_step_sequence, after_artifact_id, limit)
            .await?;
        if detail.run.state == RunState::Queued {
            let (_, conflict) =
                active_run_counts(self.store.as_ref(), &detail.run, &HashSet::new()).await?;
            detail.repository_conflict_run_id = conflict;
        }
        Ok(detail)
    }

    pub async fn read_artifact_chunk(
        &self,
        run_id: AgentRunId,
        artifact_id: String,
        offset: u64,
        max_bytes: u32,
    ) -> Result<AgentArtifactChunk> {
        self.get(run_id).await?;
        if max_bytes == 0 || max_bytes > AGENT_ARTIFACT_CHUNK_BYTES {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest });
        }
        if self.store.agent_artifact_run_id(artifact_id.clone()).await? != run_id {
            return Err(Error::AgentHistory {
                reason: AgentHistoryRejection::ArtifactMissing { artifact_id },
            });
        }
        let root = self
            .history_root
            .clone()
            .ok_or(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })?;
        AgentHistoryService::new(Arc::clone(&self.store), root)
            .artifact_chunk(artifact_id, offset, max_bytes)
            .await
    }

    pub async fn remove_completed_author_worktree(&self, run_id: AgentRunId) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if record.run.kind != RunKind::Author
            || record.run.state != RunState::Completed
            || record.run.disposition != WorktreeDisposition::CleanRemovable
        {
            return Err(Error::invalid_agent_run(InvalidRequestSite::AuthorWorktreeNotRemovable));
        }
        let admission = self.admit_source(&record)?;
        let identity = AgentWorktreeIdentity {
            repository_id: record.run.repository_id.clone(),
            worktree_id: record.run.worktree_id.ok_or_else(persistence)?,
            canonical_path: PathBuf::from(
                record.run.worktree_path.as_deref().ok_or_else(persistence)?,
            ),
            admin_identity: record.worktree_admin_identity.clone().ok_or_else(persistence)?,
        };
        let source = admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
        git_engine::remove_clean_agent_worktree(source, &identity)?;
        let (next, step) = apply_run_transition(
            &record,
            &RunTransition::Cleanup(WorktreeDisposition::Removed),
            now_ms()?.max(record.run.updated_at_ms),
        )?;
        self.store.transition_agent_run(run_id, record.run.revision, next, step).await
    }

    pub async fn cleanup_terminal_run(
        &self,
        run_id: AgentRunId,
        expected_revision: u64,
    ) -> Result<AgentRunCleanup> {
        let _dispatch = self.dispatch_lock.lock().await;
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if record.run.revision != expected_revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if self.live.lock().await.contains_key(&run_id)
            || !matches!(
                record.run.state,
                RunState::Completed | RunState::Failed | RunState::Cancelled
            )
        {
            return Err(Error::invalid_agent_run(InvalidRequestSite::TerminalRunCleanupRefused));
        }
        if record.run.kind == RunKind::Author && record.run.state == RunState::Completed {
            return Err(Error::invalid_agent_run(InvalidRequestSite::TerminalRunPendingPublish));
        }
        if record.run.disposition == WorktreeDisposition::Removed
            || record.run.worktree_id.is_none()
        {
            return Ok(AgentRunCleanup::AlreadyAbsent(record.run));
        }
        let admission = self.admit_source(&record)?;
        let identity = AgentWorktreeIdentity {
            repository_id: record.run.repository_id.clone(),
            worktree_id: record.run.worktree_id.ok_or_else(persistence)?,
            canonical_path: PathBuf::from(
                record.run.worktree_path.as_deref().ok_or_else(persistence)?,
            ),
            admin_identity: record.worktree_admin_identity.clone().ok_or_else(persistence)?,
        };
        let source = admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
        let removal = git_engine::remove_terminal_agent_worktree(source, &identity)?;
        let (next, step) = apply_run_transition(
            &record,
            &RunTransition::Cleanup(WorktreeDisposition::Removed),
            now_ms()?.max(record.run.updated_at_ms),
        )?;
        let run = self.store.transition_agent_run(run_id, expected_revision, next, step).await?;
        Ok(match removal {
            git_engine::AgentWorktreeRemoval::Removed => AgentRunCleanup::Removed(run),
            git_engine::AgentWorktreeRemoval::AlreadyAbsent => AgentRunCleanup::AlreadyAbsent(run),
        })
    }

    pub async fn abandon_author_worktrees(&self, run_ids: &[AgentRunId]) -> Result<()> {
        let mut abandoned = self.abandoned_authors.lock().await;
        abandoned.extend(run_ids.iter().copied());
        let mut first_error = None;
        for run_id in run_ids {
            let run = match self.get(*run_id).await {
                Ok(run) => run,
                Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => continue,
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    continue;
                }
            };
            if run.state == RunState::Completed
                && run.disposition == WorktreeDisposition::CleanRemovable
            {
                match self.remove_completed_author_worktree(*run_id).await {
                    Ok(_) => {
                        abandoned.remove(run_id);
                    }
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            } else if (run.state == RunState::Completed
                && run.disposition != WorktreeDisposition::Active)
                || matches!(
                    run.state,
                    RunState::Cancelled | RunState::Failed | RunState::RecoveryBlocked
                )
            {
                abandoned.remove(run_id);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    async fn cleanup_abandoned_author(&self, run_id: AgentRunId) -> Result<()> {
        let mut abandoned = self.abandoned_authors.lock().await;
        if !abandoned.contains(&run_id) {
            return Ok(());
        }
        let run = self.get(run_id).await?;
        if run.state == RunState::Completed
            && run.disposition == WorktreeDisposition::CleanRemovable
        {
            self.remove_completed_author_worktree(run_id).await?;
        }
        abandoned.remove(&run_id);
        Ok(())
    }

    pub async fn verify_fence(&self, run_id: AgentRunId, expected_fence: u64) -> Result<()> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if record.lease_fence != Some(expected_fence) {
            return Err(run_error(AgentRunError::LeaseFenced {
                run_id: run_id.to_hex(),
                attempt: record.run.attempt.value(),
            }));
        }
        Ok(())
    }

    async fn bus_admission(
        &self,
        run_id: AgentRunId,
    ) -> Result<(RepositoryAdmission, AgentRunRecord)> {
        let record = self.store.get_agent_run(run_id).await?;
        self.scope.require_granted_common_directory(Path::new(&record.run.repository_id))?;
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let admission = self.scope.admit(&path)?;
        if admission.common() != Path::new(&record.run.repository_id) {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        Ok((admission, record))
    }

    fn validate_bus_worktree(
        admission: &RepositoryAdmission,
        record: &AgentRunRecord,
    ) -> Result<()> {
        let run_id = record.run.run_id;
        let Some(worktree_id) = record.run.worktree_id else {
            return Ok(());
        };
        let path =
            record.run.worktree_path.as_ref().ok_or_else(|| {
                run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
            })?;
        let admin = record
            .worktree_admin_identity
            .as_ref()
            .ok_or_else(|| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?;
        let repository_path = admission
            .local()
            .to_str()
            .ok_or_else(|| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?;
        let identity = AgentWorktreeIdentity {
            repository_id: record.run.repository_id.clone(),
            worktree_id,
            canonical_path: PathBuf::from(path.as_str()),
            admin_identity: admin.clone(),
        };
        inspect_agent_worktree(repository_path, &identity)
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?;
        Ok(())
    }

    pub async fn get_run_bus_mailboxes(
        &self,
        bus: BusService,
        run_id: AgentRunId,
    ) -> Result<Vec<BusMailbox>> {
        self.get_run_bus_mailboxes_after(bus, run_id, std::future::ready(())).await
    }

    async fn get_run_bus_mailboxes_after(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        after_admission: impl Future<Output = ()>,
    ) -> Result<Vec<BusMailbox>> {
        let (admission, record) = self.bus_admission(run_id).await?;
        after_admission.await;
        let scope = Arc::clone(&self.scope);
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        tokio::task::spawn_blocking(move || {
            scope.with_valid_admission(&admission, || {
                Self::validate_bus_worktree(&admission, &record)?;
                runtime.block_on(bus.run_mailboxes(run_id))
            })
        })
        .await
        .map_err(|_| persistence())?
    }

    #[cfg(feature = "test-support")]
    pub async fn get_run_bus_mailboxes_after_for_test(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        after_admission: impl Future<Output = ()>,
    ) -> Result<Vec<BusMailbox>> {
        self.get_run_bus_mailboxes_after(bus, run_id, after_admission).await
    }

    pub async fn set_run_bus_mailbox_mode(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
    ) -> Result<()> {
        self.set_run_bus_mailbox_mode_after(bus, run_id, principal, mode, std::future::ready(()))
            .await
    }

    async fn set_run_bus_mailbox_mode_after(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
        after_admission: impl Future<Output = ()>,
    ) -> Result<()> {
        let (admission, record) = self.bus_admission(run_id).await?;
        after_admission.await;
        let scope = Arc::clone(&self.scope);
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        tokio::task::spawn_blocking(move || {
            scope.with_valid_admission(&admission, || {
                Self::validate_bus_worktree(&admission, &record)?;
                runtime.block_on(bus.set_run_mailbox_mode(run_id, principal, mode))
            })
        })
        .await
        .map_err(|_| persistence())?
    }

    #[cfg(feature = "test-support")]
    pub async fn set_run_bus_mailbox_mode_after_for_test(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
        after_admission: impl Future<Output = ()>,
    ) -> Result<()> {
        self.set_run_bus_mailbox_mode_after(bus, run_id, principal, mode, after_admission).await
    }

    pub async fn held_run_bus_page(
        &self,
        bus: &BusService,
        run_id: AgentRunId,
        request: BusPageRequest,
    ) -> Result<BusPage> {
        let (admission, record) = self.bus_admission(run_id).await?;
        let scope = Arc::clone(&self.scope);
        let bus = bus.clone();
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        tokio::task::spawn_blocking(move || {
            scope.with_valid_admission(&admission, || {
                Self::validate_bus_worktree(&admission, &record)?;
                runtime.block_on(bus.held_run_page(run_id, request))
            })
        })
        .await
        .map_err(|_| persistence())?
    }

    pub async fn release_held_run_bus_delivery(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> Result<bool> {
        let (admission, record) = self.bus_admission(run_id).await?;
        let scope = Arc::clone(&self.scope);
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        tokio::task::spawn_blocking(move || {
            scope.with_valid_admission(&admission, || {
                Self::validate_bus_worktree(&admission, &record)?;
                runtime.block_on(bus.release_held_run_delivery(run_id, principal, delivery_id))
            })
        })
        .await
        .map_err(|_| persistence())?
    }

    pub async fn get_author_artifact(&self, run_id: AgentRunId) -> Result<AuthorArtifact> {
        let record = self.store.get_agent_run(run_id).await?;
        self.scope.require_granted_common_directory(Path::new(&record.run.repository_id))?;
        if self.admit_record(&record).is_err() {
            return Ok(AuthorArtifact::Unavailable {
                reason: AuthorArtifactUnavailableReason::RepositoryUnavailable,
            });
        }
        let repository_path = match self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))
        {
            Ok(path) => path.to_str().ok_or_else(persistence)?.to_owned(),
            Err(_) => {
                return Ok(AuthorArtifact::Unavailable {
                    reason: AuthorArtifactUnavailableReason::RepositoryUnavailable,
                });
            }
        };
        tokio::task::spawn_blocking(move || author_artifact(&repository_path, &record, &GitAuthor))
            .await
            .map_err(|_| persistence())?
    }

    pub async fn publish_author(
        &self,
        admission: Arc<RepositoryAdmission>,
        run_id: AgentRunId,
    ) -> Result<AuthorPublishOutcome> {
        let record = self.store.get_agent_run(run_id).await?;
        if Path::new(&record.run.repository_id) != admission.common() {
            return Err(Error::RepositoryNotInSession { path: None });
        }
        let sql = Arc::clone(&self.store);
        let gate = Arc::new(LeaseMutationAdmission::new(
            Arc::clone(&self.scope),
            Arc::clone(&self.leases),
        ));
        execute_guarded_stack_mutation(
            &self.scheduler,
            Arc::clone(&self.scope),
            admission,
            gate,
            MutationInterruption::Unsupported,
            None,
            move |path, context| {
                context.checkpoint()?;
                let repository_path = path
                    .to_str()
                    .ok_or(Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
                let runtime = tokio::runtime::Handle::try_current()
                    .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
                runtime.block_on(publish_author_run(
                    repository_path,
                    &record,
                    sql.as_ref(),
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                ))
            },
        )
        .await
    }

    pub async fn read_validated_output(&self, run_id: AgentRunId) -> Result<AgentRunOutput> {
        let slot = {
            let _dispatch = self.dispatch_lock.lock().await;
            let record = self.store.get_agent_run(run_id).await?;
            self.admit_record(&record)?;
            let retained = self
                .retained_outputs
                .lock()
                .await
                .get(&run_id)
                .and_then(|slots| slots.front().cloned());
            match retained {
                Some(slot) => Some(slot),
                None => self.outputs.lock().await.get(&run_id).cloned(),
            }
        };
        let Some(slot) = slot else {
            return self.read_retained_output_or_reference(run_id).await;
        };
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.read_after_selection {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        let mut failure_settlement_deadline = None;
        let stop_unconfirmed =
            || run_error(AgentRunError::StopUnconfirmed { run_id: run_id.to_hex() });
        loop {
            let settled = self.settlement_notify.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            let notified = slot.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let value = slot.value.lock().await;
            if value.is_none() {
                let finished = slot.finished.load(Ordering::Acquire);
                drop(value);
                let _dispatch = self.dispatch_lock.lock().await;
                let terminal = matches!(
                    self.store.get_agent_run(run_id).await?.run.state,
                    RunState::Completed
                        | RunState::Failed
                        | RunState::Cancelled
                        | RunState::RecoveryBlocked
                );
                drop(_dispatch);
                if finished && terminal {
                    return self.read_retained_output_or_reference(run_id).await;
                }
                if slot.consumed.load(Ordering::Acquire) {
                    return self.read_retained_output_or_reference(run_id).await;
                }
                notified.await;
                continue;
            }
            drop(value);
            let _dispatch = self.dispatch_lock.lock().await;
            let current_run = self.store.get_agent_run(run_id).await?.run;
            let current_state = current_run.state;
            let mut value = slot.value.lock().await;
            if value.is_none() {
                if slot.consumed.load(Ordering::Acquire) {
                    drop(value);
                    drop(_dispatch);
                    return self.read_retained_output_or_reference(run_id).await;
                }
                continue;
            }
            let retained = self
                .retained_outputs
                .lock()
                .await
                .get(&run_id)
                .and_then(|slots| slots.front())
                .is_some_and(|front| Arc::ptr_eq(front, &slot));
            if !retained
                && !self
                    .outputs
                    .lock()
                    .await
                    .get(&run_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &slot))
            {
                drop(value);
                drop(_dispatch);
                return self.read_retained_output_or_reference(run_id).await;
            }
            if !retained
                && matches!(value.as_ref(), Some(Err(_)))
                && matches!(current_state, RunState::Running | RunState::RecoveryBlocked)
            {
                drop(value);
                drop(_dispatch);
                if current_run.failure == Some(RunFailure::StopUnconfirmed)
                    || self.terminal_recovery.lock().await.contains_key(&run_id)
                {
                    return Err(stop_unconfirmed());
                }
                let deadline = failure_settlement_deadline.get_or_insert_with(|| {
                    tokio::time::Instant::now() + INBOX_OUTPUT_SETTLEMENT_TIMEOUT
                });
                tokio::time::timeout_at(*deadline, settled)
                    .await
                    .map_err(|_| stop_unconfirmed())?;
                continue;
            }
            if let Some(Ok(output)) = value.as_ref()
                && let Some(root) = &slot.artifact_root
            {
                let history = crate::agent_history::AgentHistoryService::new(
                    Arc::clone(&self.store),
                    root.clone(),
                );
                let mut artifact_id = slot.artifact_id.lock().await;
                if output.terminal() == RunTerminal::Failed && artifact_id.is_none() {
                    let artifacts = retained_output_artifacts(
                        &history,
                        run_id,
                        std::slice::from_ref(&slot.artifact_kind),
                    )
                    .await?;
                    *artifact_id = artifacts
                        .into_iter()
                        .next()
                        .ok_or_else(persistence)?
                        .map(|artifact| artifact.id);
                }
                if output.terminal() != RunTerminal::Failed
                    && artifact_id.is_none()
                    && !slot.artifact_capacity.load(Ordering::Acquire)
                {
                    let artifact = history
                        .record_artifact(
                            run_id,
                            None,
                            slot.artifact_kind.clone(),
                            output.text().as_str().as_bytes().to_vec(),
                            now_ms()?,
                        )
                        .await;
                    match artifact {
                        Ok(artifact) => *artifact_id = Some(artifact.id),
                        Err(error)
                            if matches!(
                                error.root_cause(),
                                Error::AgentHistory {
                                    reason: AgentHistoryRejection::ArtifactCapacity
                                }
                            ) =>
                        {
                            slot.artifact_capacity.store(true, Ordering::Release);
                        }
                        Err(error) => return Err(error),
                    }
                }
                if let Some(id) = artifact_id.as_ref() {
                    let chunk = history
                        .artifact_chunk(id.clone(), 0, RUN_OUTPUT_ARTIFACT_READ_BYTES)
                        .await?;
                    if !chunk.eof || chunk.bytes.as_slice() != output.text().as_str().as_bytes() {
                        return Err(Error::AgentHistory {
                            reason: AgentHistoryRejection::ArtifactDigestMismatch {
                                artifact_id: id.clone(),
                            },
                        });
                    }
                } else if !slot.artifact_capacity.load(Ordering::Acquire)
                    && (output.terminal() != RunTerminal::Failed
                        || current_state == RunState::Failed)
                {
                    return Err(run_error(AgentRunError::ArtifactReferenceRequired {
                        run_id: run_id.to_hex(),
                    }));
                }
            }
            if !retained
                && let Some(Ok(output)) = value.as_ref()
                && output.terminal() == RunTerminal::Failed
                && let Some(root) = &slot.artifact_root
                && matches!(current_state, RunState::Failed | RunState::RecoveryBlocked)
            {
                let history = AgentHistoryService::new(Arc::clone(&self.store), root.clone());
                match history.run_output_text(run_id).await? {
                    Some(persisted) if persisted != output.text().as_str() => {
                        return Err(persistence());
                    }
                    None if current_state == RunState::Failed => {
                        return Err(run_error(AgentRunError::ArtifactReferenceRequired {
                            run_id: run_id.to_hex(),
                        }));
                    }
                    _ => {}
                }
            }
            if !retained {
                self.store.consume_agent_run_unread_output(run_id).await?;
            }
            let result = value.take().ok_or_else(persistence)?;
            drop(value);
            slot.consumed.store(true, Ordering::Release);
            if retained {
                let mut outputs = self.retained_outputs.lock().await;
                if let Some(slots) = outputs.get_mut(&run_id) {
                    if slots.front().is_some_and(|front| Arc::ptr_eq(front, &slot)) {
                        slots.pop_front();
                    }
                    if slots.is_empty() {
                        outputs.remove(&run_id);
                    }
                }
            } else {
                let mut outputs = self.outputs.lock().await;
                if outputs.get(&run_id).is_some_and(|current| Arc::ptr_eq(current, &slot)) {
                    outputs.remove(&run_id);
                }
            }
            self.queue_notify.notify_one();
            drop(_dispatch);
            if matches!(
                current_state,
                RunState::Completed
                    | RunState::Failed
                    | RunState::Cancelled
                    | RunState::RecoveryBlocked
            ) && result.is_err()
            {
                return self.read_retained_output_or_reference(run_id).await;
            }
            return result;
        }
    }

    async fn read_retained_output_or_reference(
        &self,
        run_id: AgentRunId,
    ) -> Result<AgentRunOutput> {
        let _dispatch = self.dispatch_lock.lock().await;
        let run = self.store.get_agent_run(run_id).await?.run;
        if !matches!(
            run.state,
            RunState::Completed
                | RunState::Failed
                | RunState::Cancelled
                | RunState::RecoveryBlocked
        ) {
            return Err(run_error(AgentRunError::ArtifactReferenceRequired {
                run_id: run_id.to_hex(),
            }));
        }
        if let Some(RunFailure::OutputInvalid { cause }) = run.failure {
            return Err(run_error(AgentRunError::OutputInvalid { run_id: run_id.to_hex(), cause }));
        }
        drop(_dispatch);
        let no_output = || run_error(AgentRunError::NoOutput { run_id: run_id.to_hex() });
        let Some(root) = self.history_root.clone() else {
            return Err(run_error(AgentRunError::ArtifactReferenceRequired {
                run_id: run_id.to_hex(),
            }));
        };
        let history = AgentHistoryService::new(Arc::clone(&self.store), root);
        let kinds = [
            format!("{RUN_OUTPUT_ARTIFACT_KIND}-{}", run.attempt.value()),
            format!("{CLI_STDERR_ARTIFACT_KIND}-{}", run.attempt.value()),
            format!("{RELAY_TRANSPORT_ARTIFACT_KIND}-{}", run.attempt.value()),
            format!("{GUEST_OUTPUT_CAUSE_ARTIFACT_KIND}-{}", run.attempt.value()),
        ];
        let mut candidates = retained_output_artifacts(&history, run_id, &kinds).await?.into_iter();
        let output = candidates.next().ok_or_else(persistence)?;
        let stderr = candidates.next().ok_or_else(persistence)?;
        let stderr = if output.is_some() { None } else { stderr };
        let mut text = String::new();
        for artifact in output.into_iter().chain(stderr).chain(candidates.flatten()) {
            if artifact.size_bytes > u64::from(RUN_OUTPUT_ARTIFACT_READ_BYTES) {
                return Err(persistence());
            }
            let chunk =
                history.artifact_chunk(artifact.id, 0, RUN_OUTPUT_ARTIFACT_READ_BYTES).await?;
            if !chunk.eof || chunk.bytes.len() as u64 != artifact.size_bytes {
                return Err(persistence());
            }
            let cause = String::from_utf8(chunk.bytes).map_err(|_| persistence())?;
            if !cause.is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&cause);
            }
        }
        if text.is_empty() {
            return Err(no_output());
        }
        let output = bounded_failed_output(run_id, text.as_bytes(), &[], 0, true, false, false)?;
        let terminal = match run.state {
            RunState::Completed => RunTerminal::Completed,
            RunState::Cancelled => RunTerminal::Cancelled,
            RunState::Failed | RunState::RecoveryBlocked => RunTerminal::Failed,
            _ => return Err(persistence()),
        };
        let retained = AgentRunOutput::new(output.text().clone(), Vec::new(), terminal)?;
        Ok(match output.truncation() {
            Some(truncation) => retained.with_truncation(truncation),
            None => retained,
        })
    }

    pub async fn get_session_description(&self, run_id: AgentRunId) -> Result<SessionDescription> {
        let run = self.get(run_id).await?;
        if run.required_isolation != IsolationClass::MicroVm
            || matches!(
                run.actual_isolation,
                Some(IsolationClass::DirectProcess | IsolationClass::OsSandbox)
            )
        {
            return Err(isolation_unavailable());
        }
        let record = self.store.get_microvm_record_for_run(run_id).await?.ok_or_else(|| {
            run_error(AgentRunError::SessionUnavailable { run_id: run_id.to_hex() })
        })?;
        if record.session.state == MicroVmState::Ready {
            let (handle, runner) = {
                let live = self.live.lock().await;
                let entry = live.get(&run_id).ok_or_else(|| {
                    run_error(AgentRunError::SessionUnavailable { run_id: run_id.to_hex() })
                })?;
                (Arc::clone(&entry.handle), Arc::clone(&entry.runner))
            };
            if !matches!(runner.inspect(handle.as_ref()).await, Ok(RunnerLiveness::Alive)) {
                return Err(run_error(AgentRunError::SessionUnavailable {
                    run_id: run_id.to_hex(),
                }));
            }
        }
        let used = ScratchLayer::recorded_used_bytes(
            &record.session.session_id,
            Path::new(&record.scratch_path),
        )
        .map_err(|_| run_error(AgentRunError::SessionUnavailable { run_id: run_id.to_hex() }))?;
        Ok(record.session.with_scratch_used_bytes(Some(used)))
    }

    pub async fn list(
        &self,
        repository_path: String,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        let repository_id = self.admit_path(&repository_path)?;
        let (rows, next) =
            self.store.list_agent_runs(repository_id, cursor, limit).await?.into_parts();
        let mut reconciled = Vec::with_capacity(rows.len());
        for run in rows {
            let record = self.store.get_agent_run(run.run_id).await?;
            reconciled.push(self.reconcile_idle_flow_run(record).await?);
        }
        AgentRunPage::new(reconciled, next)
    }

    pub async fn metrics(
        &self,
        repository_path: String,
        run_ids: Vec<AgentRunId>,
    ) -> Result<Vec<(AgentRunId, AgentRunMetrics)>> {
        self.admit_path(&repository_path)?;
        if run_ids.len() > MAX_PAGE_ROWS {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest });
        }
        self.store.list_agent_run_metrics(run_ids).await
    }

    pub async fn list_worktree_ownership(
        &self,
        repository_path: String,
    ) -> Result<AgentWorktreeOwnershipSnapshot> {
        validate_agent_run_repository_path(&repository_path)?;
        let path = Path::new(&repository_path);
        if !path_available(path)? {
            return Ok(AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path });
        }
        let repository_id = match self.admit_path(&repository_path) {
            Ok(repository_id) => repository_id,
            Err(error) => {
                if !path_available(path)? {
                    return Ok(AgentWorktreeOwnershipSnapshot::RepositoryUnavailable {
                        repository_path,
                    });
                }
                return Err(error);
            }
        };
        let worktrees = match list_worktrees(&repository_path) {
            Ok(worktrees) => worktrees,
            Err(error) => {
                if !path_available(path)? {
                    return Ok(AgentWorktreeOwnershipSnapshot::RepositoryUnavailable {
                        repository_path,
                    });
                }
                return Err(error);
            }
        };
        let mut records: HashMap<String, Vec<AgentRunRecord>> = HashMap::new();
        let mut cursor = None;
        loop {
            let page = self
                .store
                .list_agent_runs(repository_id.clone(), cursor, AGENT_RUN_PAGE_LIMIT)
                .await?;
            let (rows, next_cursor) = page.into_parts();
            for run in rows {
                if let Some(path) = run.worktree_path
                    && run.disposition != WorktreeDisposition::Removed
                {
                    let record = self.store.get_agent_run(run.run_id).await?;
                    if record.run.repository_id == repository_id
                        && record.run.worktree_path.as_deref() == Some(path.as_str())
                    {
                        records.entry(path).or_default().push(record);
                    }
                }
            }
            match next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        let mut rows = Vec::with_capacity(worktrees.len());
        let mut listed_paths = HashSet::with_capacity(worktrees.len());
        for worktree in worktrees {
            listed_paths.insert(worktree.path.clone());
            let mut availability = if worktree.prunable
                || worktree.unavailable_reason.is_some()
                || !path_available(Path::new(&worktree.path))?
            {
                AgentWorktreeAvailability::Unavailable
            } else {
                AgentWorktreeAvailability::Available
            };
            let mut owner = None;
            if availability == AgentWorktreeAvailability::Available
                && let Some(candidates) = records.get(&worktree.path)
            {
                for record in candidates {
                    let worktree_id = record.run.worktree_id.ok_or_else(persistence)?;
                    let admin_identity =
                        record.worktree_admin_identity.as_ref().ok_or_else(persistence)?;
                    let identity = AgentWorktreeIdentity {
                        repository_id: repository_id.clone(),
                        worktree_id,
                        canonical_path: PathBuf::from(&worktree.path),
                        admin_identity: admin_identity.clone(),
                    };
                    match inspect_agent_worktree(&repository_path, &identity) {
                        Ok(_) => {
                            if owner.is_some() {
                                return Err(persistence());
                            }
                            owner = Some(AgentWorktreeOwner {
                                repository_id: repository_id.clone(),
                                worktree_id,
                                worktree_path: worktree.path.clone(),
                                run_id: record.run.run_id,
                                state: record.run.state,
                            });
                        }
                        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            if !path_available(Path::new(&worktree.path))? {
                availability = AgentWorktreeAvailability::Unavailable;
                owner = None;
            }
            rows.push(AgentWorktreeOwnership { worktree, owner, availability });
        }
        let mut vanished_paths = records
            .keys()
            .filter(|recorded_path| !listed_paths.contains(*recorded_path))
            .cloned()
            .collect::<Vec<_>>();
        vanished_paths.sort();
        for vanished_path in vanished_paths {
            if path_available(Path::new(&vanished_path))? {
                continue;
            }
            rows.push(AgentWorktreeOwnership {
                worktree: shared_types::Worktree {
                    path: vanished_path,
                    branch_name: None,
                    head_oid: None,
                    locked: false,
                    lock_reason: None,
                    prunable: true,
                    is_current: false,
                    unavailable_reason: None,
                },
                owner: None,
                availability: AgentWorktreeAvailability::Unavailable,
            });
        }
        if !path_available(path)? {
            return Ok(AgentWorktreeOwnershipSnapshot::RepositoryUnavailable { repository_path });
        }
        Ok(AgentWorktreeOwnershipSnapshot::Available { rows })
    }

    pub(crate) async fn cancel_current_local_review_run(
        &self,
        run_id: AgentRunId,
    ) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        if matches!(
            record.run.state,
            RunState::Completed | RunState::Idle | RunState::Failed | RunState::Cancelled
        ) {
            self.admit_record(&record)?;
            return Ok(record.run);
        }
        self.cancel(run_id, record.run.revision).await
    }

    pub async fn cancel(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let run = Box::pin(self.control(run_id, revision, Control::Cancel)).await?;
        if matches!(run.state, RunState::Cancelled | RunState::Failed) {
            self.release_orphaned_terminal_output(run_id).await?;
        }
        Ok(run)
    }

    async fn release_orphaned_terminal_output(&self, run_id: AgentRunId) -> Result<()> {
        if self.outputs.lock().await.contains_key(&run_id) {
            return Ok(());
        }
        if self.retained_outputs.lock().await.contains_key(&run_id) {
            return Ok(());
        }
        self.store.release_terminal_agent_run_output(run_id).await?;
        self.queue_notify.notify_one();
        Ok(())
    }

    async fn release_orphaned_terminal_outputs(&self) -> Result<()> {
        for run_id in self.store.terminal_agent_run_output_reservations().await? {
            if !self.permits_run(run_id)? {
                continue;
            }
            let record = self.store.get_agent_run(run_id).await?;
            if !self.in_reconciliation_scope(&record) {
                continue;
            }
            self.release_orphaned_terminal_output(run_id).await?;
        }
        Ok(())
    }

    pub async fn pause(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        Box::pin(self.control(run_id, revision, Control::Pause)).await
    }

    pub async fn resume(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.scope.require_granted_common_directory(Path::new(&record.run.repository_id))?;
        if record.input.is_none() {
            return Err(run_error(AgentRunError::InputUnavailable { run_id: run_id.to_hex() }));
        }
        self.select_runner(record.run.required_isolation)?;
        if record.run.required_isolation == IsolationClass::OsSandbox {
            self.require_os_sandbox_opt_in(Path::new(&record.run.repository_id))?;
        }
        #[cfg(feature = "test-support")]
        if record.run.required_isolation == IsolationClass::DirectProcess
            && (record.run.kind != RunKind::LocalTask
                || !self.current_launch()?.proves_local_task_ref(&record.task_ref))
        {
            return Err(isolation_unavailable());
        }
        self.admit_record(&record)?;
        if record.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if !matches!(record.run.state, RunState::Paused | RunState::Idle) {
            return Err(invalid_transition(record.run.state, RunState::Queued));
        }
        let cli = self.cli_for_run(record.run.kind, record.input.as_ref())?;
        self.resolve_run_launch(record.run.required_isolation, cli)?;
        let _dispatch = self.dispatch_lock.lock().await;
        let unread = self.store.agent_run_has_unread_output(run_id).await?;
        let retain_unread = record.run.state == RunState::Idle && unread;
        if unread && !retain_unread {
            return Err(run_error(AgentRunError::OutputUnread { run_id: run_id.to_hex() }));
        }
        self.dispatch_capacity(&record)?;
        if self.worktree_changed(&record) {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        let source = PathBuf::from(record.source_worktree_path.as_deref().ok_or_else(persistence)?);
        let admission = self.scope.admit(&source)?;
        if admission.common() != Path::new(&record.run.repository_id)
            || admission.canonical() != source
        {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        self.scope.validate_repository_admission(&admission)?;
        if self.owner_live(&record)? {
            return Err(self.owner_conflict(&record)?);
        }
        let resume_at_ms = now_ms()?.max(record.run.updated_at_ms);
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.resume_before_transition {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        if record.run.state == RunState::Idle
            && let Some(delivery_id) =
                self.store.pending_agent_run_inbox_wake(run_id, revision).await?
        {
            self.store.record_agent_run_inbox_wake(run_id, delivery_id, revision).await?;
        }
        let (queued, step) =
            apply_run_transition(&record, &RunTransition::ResumeQueued, resume_at_ms)?;
        self.store
            .transition_agent_run_requeueing_output(run_id, revision, queued, step, retain_unread)
            .await?;
        if retain_unread {
            let previous = self.outputs.lock().await.remove(&run_id);
            if let Some(slot) = previous {
                let _value = slot.value.lock().await;
                if !slot.consumed.load(Ordering::Acquire) {
                    self.retained_outputs
                        .lock()
                        .await
                        .entry(run_id)
                        .or_default()
                        .push_back(Arc::clone(&slot));
                }
            }
        }
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.resume_after_transition {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        self.paused_proofs.lock().await.remove(&run_id);
        self.start_queue_worker();
        self.queue_notify.notify_one();
        Box::pin(self.drain_queue_locked(Some(run_id))).await?;
        Ok(self.store.get_agent_run(run_id).await?.run)
    }

    pub async fn events_since(
        &self,
        repository_path: String,
        sequence: u64,
    ) -> Result<Vec<AgentRunEvent>> {
        let repository_id = self.admit_path(&repository_path)?;
        self.store.agent_run_events_since(repository_id, sequence, AGENT_RUN_PAGE_LIMIT).await
    }

    pub async fn replay_events_since(
        &self,
        repository_path: String,
        sequence: u64,
    ) -> Result<AgentRunReplay> {
        let repository_id = self.admit_path(&repository_path)?;
        let events = self
            .store
            .agent_run_events_since(repository_id, sequence, AGENT_RUN_REPLAY_CAPACITY)
            .await?;
        Ok(classify_run_replay(sequence, events))
    }

    pub async fn reconcile(&self) -> Result<agents::ReconcileReport> {
        Box::pin(self.reconcile_inner(ReconcileScope::All)).await
    }

    async fn reconcile_inner(&self, scope: ReconcileScope) -> Result<agents::ReconcileReport> {
        let _reconcile = self.reconcile_lock.lock().await;
        let (recovery_pending, direct_recovery_pending) = if scope == ReconcileScope::All {
            (
                self.retry_unsettled_microvm_recoveries().await?,
                self.retry_terminal_direct_recoveries().await?,
            )
        } else {
            (false, false)
        };
        if scope == ReconcileScope::All {
            self.reconcile_terminal_recovery().await?;
            self.retry_pending_recovery_proofs().await;
        }
        let mut cursor = None;
        let mut report = agents::ReconcileReport::default();
        let mut queued = false;
        let mut waiting = false;
        let mut live_agents = HashSet::new();
        loop {
            let page =
                self.store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
            for mut record in page.rows {
                if !self.permits_run(record.run.run_id)? {
                    continue;
                }
                if !self.in_reconciliation_scope(&record) {
                    live_agents.insert(record.run.run_id);
                    continue;
                }
                if scope == ReconcileScope::Blocked && record.run.state != RunState::RecoveryBlocked
                {
                    continue;
                }
                report.examined = report.examined.checked_add(1).ok_or_else(persistence)?;
                let reconciled = self.reconcile_idle_flow_run(record.clone()).await?;
                if reconciled.state != record.run.state {
                    report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                    if matches!(
                        reconciled.state,
                        RunState::Failed | RunState::Cancelled | RunState::Completed
                    ) {
                        continue;
                    }
                    record = self.store.get_agent_run(reconciled.run_id).await?;
                }
                let owner_live = if matches!(
                    record.run.state,
                    RunState::Queued
                        | RunState::Idle
                        | RunState::Paused
                        | RunState::WaitingForAccount
                ) {
                    false
                } else {
                    match self.owner_live(&record) {
                        Ok(live) => live,
                        Err(error)
                            if shared_errors::is_repository_unavailable_code(error.code()) =>
                        {
                            false
                        }
                        Err(error) => return Err(error),
                    }
                };
                let mut unavailable =
                    self.admit_record(&record).is_err() || self.worktree_changed(&record);
                if owner_live {
                    live_agents.insert(record.run.run_id);
                }
                let lost_local_handle = !unavailable
                    && owner_live
                    && matches!(
                        record.run.state,
                        RunState::Running | RunState::Pausing | RunState::Cancelling
                    )
                    && !self.live.lock().await.contains_key(&record.run.run_id);
                let mut recovery_refused = false;
                if !unavailable
                    && !owner_live
                    && matches!(record.run.state, RunState::Preparing | RunState::RecoveryBlocked)
                    && record.run.worktree_id.is_none()
                {
                    match self.recover_orphan(&record).await {
                        Ok(Some(recovered)) => {
                            record = recovered;
                            report.settled =
                                report.settled.checked_add(1).ok_or_else(persistence)?;
                        }
                        Ok(None) => {}
                        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {
                            unavailable = true
                        }
                        Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } }) => {
                            recovery_refused = true
                        }
                        Err(error) => return Err(error),
                    }
                }
                let recovery_runner =
                    self.backend.borrow().runner_for(record.run.required_isolation);
                let stop = if unavailable
                    || owner_live
                    || recovery_refused
                    || matches!(
                        record.run.state,
                        RunState::Queued
                            | RunState::Idle
                            | RunState::Paused
                            | RunState::WaitingForAccount
                    ) {
                    None
                } else {
                    let fence = match record.lease_fence {
                        Some(value) => match RepositoryLeaseFence::new(value) {
                            Ok(fence) => Some(fence),
                            Err(error) => {
                                eprintln!("agent run recovery fence invalid: {error}");
                                None
                            }
                        },
                        None => None,
                    };
                    match (fence, recovery_runner.as_ref()) {
                        (Some(fence), Some(runner)) => match runner
                            .recover_lost(record.run.run_id, record.run.attempt, fence)
                            .await
                        {
                            Ok(Some(proof))
                                if proof.matches_attempt(
                                    record.run.run_id,
                                    record.run.attempt,
                                    fence,
                                ) =>
                            {
                                Some(proof)
                            }
                            Ok(_) => None,
                            Err(error) => {
                                self.log_microvm_recovery_error_once(record.run.run_id, &error)
                                    .await;
                                None
                            }
                        },
                        _ => None,
                    }
                };
                let recovery_permit = if stop.is_some() {
                    match self.advance_reconcile_fence(&record) {
                        Ok(permit) => Some(permit),
                        Err(error) => {
                            eprintln!("agent run recovery fence unavailable: {error}");
                            None
                        }
                    }
                } else {
                    None
                };
                let stopped = match (stop, recovery_permit.as_ref(), record.lease_fence) {
                    (Some(proof), Some(permit), Some(old_fence)) => {
                        let old_fence =
                            RepositoryLeaseFence::new(old_fence).map_err(|_| persistence())?;
                        proof.confirms_fenced_attempt(
                            record.run.run_id,
                            record.run.attempt,
                            old_fence,
                            permit.grant().record().fence(),
                        )
                    }
                    _ => false,
                };
                let transition = if owner_live && unavailable {
                    None
                } else if unavailable
                    && !(record.run.state == RunState::RecoveryBlocked
                        && matches!(
                            record.run.failure.as_ref(),
                            Some(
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
                            )
                        ))
                {
                    match record.run.state {
                        RunState::RecoveryBlocked
                            if record.run.failure == Some(RunFailure::WorktreeChanged) =>
                        {
                            None
                        }
                        RunState::RecoveryBlocked => {
                            Some(RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged))
                        }
                        RunState::Idle | RunState::Paused if record.owner_instance_id.is_some() => {
                            Some(RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged))
                        }
                        RunState::Queued
                        | RunState::Idle
                        | RunState::Paused
                        | RunState::WaitingForAccount => {
                            Some(RunTransition::Failed(RunFailure::WorktreeChanged))
                        }
                        _ => Some(RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged)),
                    }
                } else if record.run.state == RunState::WaitingForAccount
                    && self.current_account_pool().is_err()
                {
                    Some(RunTransition::Failed(RunFailure::Admission))
                } else if lost_local_handle {
                    Some(RunTransition::unconfirmed_stop(&record.run))
                } else {
                    match record.run.state {
                        RunState::Queued
                        | RunState::Idle
                        | RunState::Paused
                        | RunState::WaitingForAccount => None,
                        _ if owner_live => None,
                        RunState::RecoveryBlocked
                        | RunState::Preparing
                        | RunState::Running
                        | RunState::Pausing
                        | RunState::Cancelling
                            if stopped =>
                        {
                            Some(if record.run.state == RunState::Cancelling {
                                RunTransition::confirmed_cancellation(&record.run)
                            } else if let Some(
                                failure @ (RunFailure::InboxDeliveryFailed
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
                                | RunFailure::InboxProtocolRejected),
                            ) = record.run.failure.as_ref()
                            {
                                RunTransition::Failed(failure.clone())
                            } else {
                                RunTransition::Failed(RunFailure::RunnerLost)
                            })
                        }
                        RunState::RecoveryBlocked
                            if record.run.failure == Some(RunFailure::StopUnconfirmed) =>
                        {
                            None
                        }
                        RunState::RecoveryBlocked
                            if matches!(
                                record.run.failure.as_ref(),
                                Some(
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
                                )
                            ) =>
                        {
                            None
                        }
                        _ => Some(RunTransition::unconfirmed_stop(&record.run)),
                    }
                };
                let mut settled = match transition {
                    Some(transition) => {
                        let next = self.terminal_transition(&record, transition).await?;
                        report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                        next
                    }
                    None => record.run,
                };
                if stopped
                    && matches!(settled.state, RunState::Failed | RunState::Cancelled)
                    && let Some(proof) = stop
                    && let Some(runner) = recovery_runner
                    && let Err(error) = runner.complete_recovery(proof).await
                {
                    self.log_recovery_completion_error_once(settled.run_id, &error).await;
                    self.pending_recovery_proofs
                        .lock()
                        .await
                        .insert(settled.run_id, PendingRecoveryProof { runner, proof });
                }
                if matches!(settled.state, RunState::Failed | RunState::Cancelled)
                    && settled.worktree_id.is_some()
                    && settled.disposition == WorktreeDisposition::Active
                {
                    let current = self.store.get_agent_run(settled.run_id).await?;
                    settled = transition_record_async(
                        self.store.as_ref(),
                        &current,
                        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                    )
                    .await?;
                    report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                }
                if settled.state == RunState::RecoveryBlocked {
                    report.blocked = report.blocked.checked_add(1).ok_or_else(persistence)?;
                }
                if settled.state == RunState::RecoveryBlocked {
                    live_agents.insert(settled.run_id);
                } else if matches!(
                    settled.state,
                    RunState::Completed | RunState::Failed | RunState::Cancelled
                ) {
                    self.microvm_recovery_errors.lock().await.remove(&settled.run_id);
                    live_agents.remove(&settled.run_id);
                }
                queued |= settled.state == RunState::Queued;
                waiting |= settled.state == RunState::WaitingForAccount;
                if settled.state == RunState::Idle && record.resume_session_id.is_some() {
                    self.spawn_idle_wake(settled.run_id);
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => {
                    if scope == ReconcileScope::All
                        && self.command_run_ids.is_none()
                        && !self.granted_only
                        && self.reconciliation_repository.is_none()
                    {
                        self.reconcile_terminal_recovery().await?;
                        let entries = self.live.lock().await;
                        live_agents.extend(entries.iter().filter_map(|(run_id, entry)| {
                            entry.account_lease.as_ref().map(|_| *run_id)
                        }));
                        let pending = self.terminal_recovery.lock().await;
                        let pending_leases = entries
                            .iter()
                            .filter_map(|(run_id, entry)| {
                                (entry.account_lease.is_some() && pending.contains_key(run_id))
                                    .then_some(*run_id)
                            })
                            .collect::<Vec<_>>();
                        drop(pending);
                        for run_id in pending_leases {
                            let record = self.store.get_agent_run(run_id).await?;
                            if matches!(
                                record.run.state,
                                RunState::Completed | RunState::Failed | RunState::Cancelled
                            ) {
                                return Err(persistence());
                            }
                        }
                        match self.current_account_pool() {
                            Ok(Some(pool)) => {
                                if let Err(error) = pool.reconcile(&live_agents) {
                                    eprintln!("agent run account reconciliation failed: {error}");
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                eprintln!("agent run account pool unavailable: {error}");
                            }
                        }
                    }
                    if scope == ReconcileScope::All {
                        self.release_orphaned_terminal_outputs().await?;
                        self.reconciled.store(true, Ordering::Release);
                        #[cfg(feature = "test-support")]
                        self.state_notify.notify_waiters();
                        if queued
                            || waiting
                            || report.blocked > 0
                            || recovery_pending
                            || direct_recovery_pending
                            || !self.pending_recovery_proofs.lock().await.is_empty()
                        {
                            self.start_queue_worker();
                            self.queue_notify.notify_one();
                        }
                    }
                    return Ok(report);
                }
            }
        }
    }

    fn start_queue_worker(&self) {
        if self.queue_worker_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let services = self.clone();
        tokio::spawn(async move {
            loop {
                if Arc::strong_count(&services.queue_lifetime) == 1 {
                    break;
                }
                if let Err(error) = Box::pin(services.reconcile_terminal_recovery()).await {
                    eprintln!("agent run terminal recovery retry failed: {error}");
                }
                services.retry_pending_recovery_proofs().await;
                if let Err(error) = Box::pin(services.retry_unsettled_microvm_recoveries()).await {
                    eprintln!("agent run microVM retirement retry failed: {error}");
                }
                if let Err(error) = Box::pin(services.retry_terminal_direct_recoveries()).await {
                    eprintln!("agent run direct retirement retry failed: {error}");
                }
                let interval = match Box::pin(services.drain_queue()).await {
                    Ok((queued, blocked)) => {
                        let recovery = if blocked {
                            Box::pin(services.reconcile_inner(ReconcileScope::Blocked))
                                .await
                                .map(|_| ())
                        } else {
                            Ok(())
                        };
                        match recovery {
                            Ok(()) if queued => QUEUE_RETRY_INTERVAL,
                            Ok(()) => QUEUE_IDLE_INTERVAL,
                            Err(error) => {
                                eprintln!("agent run blocked recovery retry failed: {error}");
                                QUEUE_RETRY_INTERVAL
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("agent run queue dispatch failed: {error}");
                        QUEUE_RETRY_INTERVAL
                    }
                };
                tokio::select! {
                    () = services.queue_notify.notified() => {}
                    () = tokio::time::sleep(interval) => {}
                }
            }
        });
    }

    async fn drain_queue(&self) -> Result<(bool, bool)> {
        let _dispatch = self.dispatch_lock.lock().await;
        if Arc::strong_count(&self.queue_lifetime) == 1 {
            return Ok((false, false));
        }
        Box::pin(self.drain_queue_locked(None)).await
    }

    async fn drain_queue_locked(&self, submitted_run: Option<AgentRunId>) -> Result<(bool, bool)> {
        let mut cursor = None;
        let mut pending = false;
        let mut blocked = false;
        loop {
            let page =
                self.store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
            for record in page.rows {
                if !self.permits_run(record.run.run_id)? {
                    continue;
                }
                if !self.in_reconciliation_scope(&record) {
                    continue;
                }
                if record.run.state == RunState::RecoveryBlocked {
                    blocked = true;
                } else if submitted_run.is_none() && record.run.state == RunState::WaitingForAccount
                {
                    let now = now_ms()?;
                    if self.admit_record(&record).is_err() || self.worktree_changed(&record) {
                        self.fail_waiting(&record, RunFailure::WorktreeChanged).await?;
                        continue;
                    }
                    if record.run.waiting_reset_at_ms.is_some_and(|reset| reset <= now) {
                        let admission = self.current_account_pool().and_then(|pool| {
                            let pool = pool.ok_or_else(persistence)?;
                            let package = self.account_package(&record)?.ok_or_else(persistence)?;
                            match pool.acquire(&package)? {
                                PoolAdmission::Leased(lease) => {
                                    pool.release(&lease)?;
                                    Ok(true)
                                }
                                PoolAdmission::Queued => Ok(false),
                            }
                        });
                        match admission {
                            Ok(true) => {
                                transition_record_async(
                                    self.store.as_ref(),
                                    &record,
                                    RunTransition::CooldownElapsed,
                                )
                                .await?;
                            }
                            Ok(false) => {}
                            Err(_) => self.fail_waiting(&record, RunFailure::Admission).await?,
                        }
                    }
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        let queued = self.store.list_queued_agent_runs_in_admission_order().await?;
        let queued_ids: HashSet<AgentRunId> =
            queued.iter().map(|record| record.run.run_id).collect();
        self.dispatch_backoff.lock().await.retain_queued(&queued_ids);
        let mut in_flight_admissions = HashSet::new();
        for record in queued {
            if !self.permits_run(record.run.run_id)? || !self.in_reconciliation_scope(&record) {
                continue;
            }
            if submitted_run != Some(record.run.run_id)
                && self
                    .dispatch_backoff
                    .lock()
                    .await
                    .is_waiting(record.run.run_id, tokio::time::Instant::now())
            {
                pending = true;
                continue;
            }
            if record.input.is_none() {
                self.fail_queued(record.run.run_id, RunFailure::Admission).await?;
                continue;
            }
            if self.admit_source(&record).is_err() {
                self.fail_queued(record.run.run_id, RunFailure::SourceUnavailable).await?;
                continue;
            }
            if self.select_runner(record.run.required_isolation).is_err() {
                self.fail_queued(record.run.run_id, RunFailure::IsolationUnavailable).await?;
                continue;
            }
            let cli = match self.cli_for_run(record.run.kind, record.input.as_ref()) {
                Ok(cli) => cli,
                Err(error) => {
                    self.settle_dispatch_error(record.run.run_id, &error).await?;
                    if submitted_run == Some(record.run.run_id) {
                        return Err(error);
                    }
                    continue;
                }
            };
            let launch = match self.resolve_run_launch(record.run.required_isolation, cli) {
                Ok(launch) => launch,
                Err(
                    Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. }
                    | Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } },
                ) => {
                    self.fail_queued(record.run.run_id, RunFailure::IsolationUnavailable).await?;
                    continue;
                }
                Err(error) => {
                    self.settle_dispatch_error(record.run.run_id, &error).await?;
                    if submitted_run == Some(record.run.run_id) {
                        return Err(error);
                    }
                    continue;
                }
            };
            let run_id = record.run.run_id;
            let dispatched =
                Box::pin(self.try_dispatch_locked(record.run, launch, &in_flight_admissions)).await;
            match &dispatched {
                Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { owner, .. } })
                    if *owner != format!("{RUN_OWNER_PREFIX}{run_id}") =>
                {
                    self.dispatch_backoff
                        .lock()
                        .await
                        .record_conflict(run_id, tokio::time::Instant::now());
                }
                Err(
                    Error::RepositoryCheckoutCoordinationBusy { .. }
                    | Error::RepositoryLeaseBusy { .. }
                    | Error::RepositoryScopeBusy
                    | Error::AgentRun {
                        reason: AgentRunError::Capacity | AgentRunError::OutputRetentionCapacity,
                    },
                ) => {
                    self.dispatch_backoff
                        .lock()
                        .await
                        .record_conflict(run_id, tokio::time::Instant::now());
                }
                _ => self.dispatch_backoff.lock().await.clear(run_id),
            }
            match dispatched {
                Ok(run) => pending |= run.state == RunState::Queued,
                Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { owner, .. } }) => {
                    pending = true;
                    if owner == format!("{RUN_OWNER_PREFIX}{run_id}") {
                        in_flight_admissions.insert(run_id);
                    }
                    continue;
                }
                Err(
                    Error::RepositoryCheckoutCoordinationBusy { .. }
                    | Error::RepositoryLeaseBusy { .. }
                    | Error::RepositoryScopeBusy
                    | Error::AgentRun {
                        reason: AgentRunError::Capacity | AgentRunError::OutputRetentionCapacity,
                    },
                ) => {
                    pending = true;
                    continue;
                }
                Err(
                    error @ Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } },
                ) => {
                    self.fail_queued(run_id, RunFailure::IsolationUnavailable).await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(error @ Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {
                    self.fail_queued(run_id, RunFailure::WorktreeChanged).await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(error @ Error::AgentRun { reason: AgentRunError::ModelRequired }) => {
                    self.fail_queued(run_id, RunFailure::ModelRequired).await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(error @ Error::AgentRun { reason: AgentRunError::InvalidRequest { site } }) => {
                    self.fail_queued(run_id, RunFailure::InvalidRequestAt(site)).await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(Error::Validation { reason }) => {
                    self.fail_queued(run_id, RunFailure::Validation { reason: reason.clone() })
                        .await?;
                    if submitted_run == Some(run_id) {
                        return Err(Error::Validation { reason });
                    }
                }
                Err(error @ Error::AgentRun { reason: AgentRunError::InputUnavailable { .. } }) => {
                    self.fail_queued(
                        run_id,
                        RunFailure::InvalidRequestAt(InvalidRequestSite::RunInputUnavailable),
                    )
                    .await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(error @ Error::AgentRun { reason: AgentRunError::OutputUnread { .. } }) => {
                    self.fail_queued(run_id, RunFailure::OutputUnread).await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(
                    error @ Error::MicroVmRefused {
                        reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                        ..
                    },
                ) => {
                    self.fail_queued(
                        run_id,
                        RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                    )
                    .await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(error) => {
                    if submitted_run == Some(run_id) {
                        self.settle_dispatch_error(run_id, &error).await?;
                        return Err(error);
                    }
                    pending = true;
                    eprintln!("agent run queued dispatch failed: {error}");
                }
            }
        }
        Ok((pending, blocked))
    }

    async fn fail_queued(&self, run_id: AgentRunId, failure: RunFailure) -> Result<()> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.state == RunState::Queued {
            let failed = match transition_record_async(
                self.store.as_ref(),
                &current,
                RunTransition::Failed(failure),
            )
            .await
            {
                Ok(failed) => failed,
                Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            if failed.worktree_id.is_some() && failed.disposition == WorktreeDisposition::Active {
                let current = self.store.get_agent_run(run_id).await?;
                transition_record_async(
                    self.store.as_ref(),
                    &current,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                )
                .await?;
            }
            #[cfg(feature = "test-support")]
            self.state_notify.notify_waiters();
        }
        Ok(())
    }

    async fn fail_waiting(&self, record: &AgentRunRecord, failure: RunFailure) -> Result<()> {
        let failed =
            transition_record_async(self.store.as_ref(), record, RunTransition::Failed(failure))
                .await?;
        if failed.worktree_id.is_some() && failed.disposition == WorktreeDisposition::Active {
            let current = self.store.get_agent_run(failed.run_id).await?;
            transition_record_async(
                self.store.as_ref(),
                &current,
                RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
            )
            .await?;
        }
        Ok(())
    }

    async fn recover_orphan(&self, record: &AgentRunRecord) -> Result<Option<AgentRunRecord>> {
        let repository = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let repository_path = repository.to_str().ok_or_else(persistence)?.to_owned();
        let path = agent_worktree_path(&repository_path, record.run.run_id)?;
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(run_error(AgentRunError::WorktreeChanged {
                    run_id: record.run.run_id.to_hex(),
                }));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err(run_error(AgentRunError::WorktreeChanged {
                    run_id: record.run.run_id.to_hex(),
                }));
            }
        }
        let admission = Arc::new(self.scope.admit(&repository)?);
        let owner = format!("{RUN_OWNER_PREFIX}{}", record.run.run_id);
        let gate = LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases));
        let permit = Arc::new(
            gate.acquire_run_lease(admission, &owner, &record.task_ref, &path)
                .map_err(map_lease_conflict)?,
        );
        let lifecycle = Arc::clone(&self.backend.borrow().lifecycle);
        let recovered = lifecycle
            .recover_orphan(
                record.run.run_id,
                record.run.revision,
                RepositoryLeaseScope { repository_path: &repository_path, permit: &permit },
                now_ms()?.max(record.run.updated_at_ms),
            )
            .await?;
        Ok(Some(recovered))
    }

    fn advance_reconcile_fence(
        &self,
        record: &AgentRunRecord,
    ) -> Result<RepositoryLocalLeasePermit> {
        let repository = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let repository_path = repository.to_str().ok_or_else(persistence)?;
        let worktree_path = agent_worktree_path(repository_path, record.run.run_id)?;
        let admission = Arc::new(self.scope.admit(&repository)?);
        let owner = format!("{RUN_OWNER_PREFIX}{}", record.run.run_id);
        LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases))
            .acquire_run_lease(admission, &owner, &record.task_ref, &worktree_path)
            .map_err(map_lease_conflict)
    }

    pub(crate) fn admit_path(&self, path: &str) -> Result<String> {
        validate_agent_run_repository_path(path)?;
        let admission = self.scope.admit(Path::new(path))?;
        repository_id(admission.common())
    }

    fn admit_record(&self, record: &AgentRunRecord) -> Result<()> {
        self.scope.require_granted_common_directory(Path::new(&record.run.repository_id))?;
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let admission = self.scope.admit(&path)?;
        if admission.common() != Path::new(&record.run.repository_id) {
            return Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        Ok(())
    }

    fn admit_source(&self, record: &AgentRunRecord) -> Result<RepositoryAdmission> {
        let source = record.source_worktree_path.as_deref().ok_or_else(|| {
            run_error(AgentRunError::WorktreeChanged { run_id: record.run.run_id.to_hex() })
        })?;
        let path = Path::new(source);
        self.scope.validate_stored_repository_grant(path, Path::new(&record.run.repository_id))?;
        let admission = self.scope.admit(path)?;
        if admission.common() != Path::new(&record.run.repository_id)
            || admission.canonical() != path
            || current_worktree_path(source)?.as_deref() != Some(source)
        {
            return Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        Ok(admission)
    }

    fn worktree_changed(&self, record: &AgentRunRecord) -> bool {
        let (Some(worktree_id), Some(path), Some(admin)) = (
            record.run.worktree_id,
            record.run.worktree_path.as_deref(),
            record.worktree_admin_identity.as_deref(),
        ) else {
            return record.run.worktree_id.is_some();
        };
        let worktree = Path::new(path);
        let Ok(repository_path) =
            self.scope.admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))
        else {
            return true;
        };
        let Some(repository_path) = repository_path.to_str() else {
            return true;
        };
        let identity = AgentWorktreeIdentity {
            repository_id: record.run.repository_id.clone(),
            worktree_id,
            canonical_path: worktree.to_path_buf(),
            admin_identity: admin.to_owned(),
        };
        inspect_agent_worktree(repository_path, &identity).is_err()
    }

    fn owner_live(&self, record: &AgentRunRecord) -> Result<bool> {
        let (Some(lease_id), Some(fence), Some(owner)) =
            (record.lease_id.as_deref(), record.lease_fence, record.owner_instance_id.as_deref())
        else {
            return Ok(false);
        };
        let common = Path::new(&record.run.repository_id);
        let (scope, path) = match self.scope.admitted_worktree_for_common_directory(common) {
            Ok(path) => (Arc::clone(&self.scope), path),
            Err(Error::RepositoryNotInSession { .. }) if !self.granted_only => {
                let root = git_engine::discover_repository_root(common, false)
                    .map_err(|_| Error::RepositoryPathUnavailable { path: common.to_path_buf() })?;
                let scope = Arc::new(RepositoryScope::default());
                scope.grant_repository_identity(
                    repository_identity_from_directory(&root)?,
                    &root,
                    GrantSource::HostConfiguration,
                )?;
                (scope, root)
            }
            Err(error) => return Err(error),
        };
        let admission = Arc::new(scope.admit(&path)?);
        if admission.common() != common {
            return Ok(false);
        }
        let repository_path = path.to_str().ok_or_else(persistence)?;
        let worktree_path = agent_worktree_path(repository_path, record.run.run_id)?;
        let backend = RepositoryLocalLeaseBackend::for_run_worktree(
            scope,
            Arc::clone(&admission),
            &worktree_path,
        )?;
        let lease = backend.live_record().map_err(|error| map_lease_error(&admission, error))?;
        Ok(lease.is_some_and(|lease| {
            lease.holder().lease_id().to_hex() == lease_id
                && lease.fence().get() == fence
                && lease.holder().owner() == owner
                && lease.status() == RepositoryLeaseStatus::Active
        }))
    }

    fn owner_conflict(&self, record: &AgentRunRecord) -> Result<Error> {
        if self.owner_live(record)? {
            return Ok(run_error(AgentRunError::LeaseOccupied {
                owner: record.owner_instance_id.clone().ok_or_else(persistence)?,
                task_id: record.task_ref.clone(),
            }));
        }
        Ok(run_error(AgentRunError::LeaseFenced {
            run_id: record.run.run_id.to_hex(),
            attempt: record.run.attempt.value(),
        }))
    }

    async fn cancel_recovery_blocked(&self, original: &AgentRunRecord) -> Result<AgentRun> {
        let _reconcile = self.reconcile_lock.lock().await;
        let record = self.store.get_agent_run(original.run.run_id).await?;
        if record.run.revision != original.run.revision {
            return Err(run_error(AgentRunError::RevisionConflict {
                run_id: original.run.run_id.to_hex(),
            }));
        }
        self.admit_record(&record)?;
        if self.worktree_changed(&record) {
            return Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        if self.owner_live(&record)? {
            return Err(self.owner_conflict(&record)?);
        }
        let old_fence = RepositoryLeaseFence::new(record.lease_fence.ok_or_else(persistence)?)
            .map_err(|_| persistence())?;
        let runner =
            self.backend.borrow().runner_for(record.run.required_isolation).ok_or_else(|| {
                run_error(AgentRunError::IsolationUnavailable {
                    required: record.run.required_isolation.to_string(),
                    micro_vm_refusal: self.recorded_refusal_for(record.run.required_isolation),
                })
            })?;
        let proof = runner
            .recover_lost(record.run.run_id, record.run.attempt, old_fence)
            .await?
            .ok_or_else(|| {
                run_error(AgentRunError::StopUnconfirmed { run_id: record.run.run_id.to_hex() })
            })?;
        let permit = self.advance_reconcile_fence(&record)?;
        if !proof.confirms_fenced_attempt(
            record.run.run_id,
            record.run.attempt,
            old_fence,
            permit.grant().record().fence(),
        ) {
            return Err(run_error(AgentRunError::StopUnconfirmed {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        let intent = self.terminal_transition(&record, RunTransition::CancelRequested).await?;
        let current = self.store.get_agent_run(intent.run_id).await?;
        let mut cancelled = self
            .terminal_transition(&current, RunTransition::confirmed_cancellation(&current.run))
            .await?;
        if let Err(error) = runner.complete_recovery(proof).await {
            self.log_recovery_completion_error_once(cancelled.run_id, &error).await;
            self.pending_recovery_proofs
                .lock()
                .await
                .insert(cancelled.run_id, PendingRecoveryProof { runner, proof });
        }
        if cancelled.worktree_id.is_some() && cancelled.disposition == WorktreeDisposition::Active {
            let current = self.store.get_agent_run(cancelled.run_id).await?;
            cancelled = self
                .terminal_transition(
                    &current,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                )
                .await?;
        }
        self.queue_notify.notify_one();
        Ok(cancelled)
    }

    async fn control(
        &self,
        run_id: AgentRunId,
        revision: u64,
        action: Control,
    ) -> Result<AgentRun> {
        #[cfg(feature = "test-support")]
        self.control_requests.send_modify(|requests| requests.push(run_id));
        let _dispatch = self.dispatch_lock.lock().await;
        let record = self.store.get_agent_run(run_id).await?;
        self.scope.require_granted_common_directory(Path::new(&record.run.repository_id))?;
        if matches!(action, Control::Cancel) {
            let source = record.source_worktree_path.as_deref().ok_or_else(|| {
                run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
            })?;
            self.scope.validate_stored_repository_grant(
                Path::new(source),
                Path::new(&record.run.repository_id),
            )?;
        }
        if record.run.revision != revision {
            if matches!(action, Control::Cancel) {
                return match record.run.state {
                    RunState::Cancelled | RunState::Failed | RunState::Completed => Ok(record.run),
                    RunState::Queued => {
                        Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }))
                    }
                    _ => Err(run_error(AgentRunError::AlreadyAdmitted { run_id: run_id.to_hex() })),
                };
            }
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if matches!(
            (action, record.run.state),
            (Control::Cancel, RunState::Cancelled) | (Control::Pause, RunState::Paused)
        ) {
            return Ok(record.run);
        }
        if matches!(action, Control::Pause)
            && !matches!(record.run.state, RunState::Running | RunState::Pausing)
        {
            return Err(invalid_transition(record.run.state, RunState::Pausing));
        }
        if matches!(action, Control::Cancel)
            && matches!(record.run.state, RunState::Completed | RunState::Failed)
        {
            return Err(invalid_transition(record.run.state, RunState::Cancelling));
        }
        if matches!(action, Control::Cancel) && record.run.state == RunState::Queued {
            #[cfg(feature = "test-support")]
            if let Some(gate) = &self.before_queued_cancel_transition {
                gate.reached.notify_one();
                gate.release.notified().await;
            }
            let cancelled = match transition_record_async(
                self.store.as_ref(),
                &record,
                RunTransition::Cancelled,
            )
            .await
            {
                Ok(cancelled) => cancelled,
                Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {
                    let winner = self.store.get_agent_run(run_id).await?;
                    return match winner.run.state {
                        RunState::Cancelled | RunState::Failed | RunState::Completed => {
                            Ok(winner.run)
                        }
                        RunState::Queued => Err(run_error(AgentRunError::RevisionConflict {
                            run_id: run_id.to_hex(),
                        })),
                        _ => Err(run_error(AgentRunError::AlreadyAdmitted {
                            run_id: run_id.to_hex(),
                        })),
                    };
                }
                Err(error) => return Err(error),
            };
            self.queue_notify.notify_one();
            if cancelled.worktree_id.is_some()
                && cancelled.disposition == WorktreeDisposition::Active
            {
                let current = self.store.get_agent_run(run_id).await?;
                return transition_record_async(
                    self.store.as_ref(),
                    &current,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                )
                .await;
            }
            return Ok(cancelled);
        }
        if matches!(action, Control::Cancel)
            && record.run.state == RunState::WaitingForAccount
            && record.owner_instance_id.is_none()
            && (self.admit_record(&record).is_err() || self.worktree_changed(&record))
        {
            transition_record_async(self.store.as_ref(), &record, RunTransition::CancelRequested)
                .await?;
            let intent = self.store.get_agent_run(run_id).await?;
            let cancelled =
                transition_record_async(self.store.as_ref(), &intent, RunTransition::Cancelled)
                    .await?;
            let cleanup = self.current_account_pool().and_then(|pool| match pool {
                Some(pool) => pool.cancel(run_id),
                None => Ok(()),
            });
            if let Err(error) = cleanup {
                eprintln!("agent run account cancellation failed: {error}");
            }
            self.queue_notify.notify_one();
            if cancelled.worktree_id.is_some()
                && cancelled.disposition == WorktreeDisposition::Active
            {
                let current = self.store.get_agent_run(run_id).await?;
                return transition_record_async(
                    self.store.as_ref(),
                    &current,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                )
                .await;
            }
            return Ok(cancelled);
        }
        if !matches!(
            record.run.state,
            RunState::Idle | RunState::Paused | RunState::WaitingForAccount
        ) {
            let mut live = self.live.lock().await;
            let Some(entry) = live.get_mut(&run_id) else {
                drop(live);
                if matches!(action, Control::Cancel)
                    && record.run.state == RunState::RecoveryBlocked
                {
                    return self.cancel_recovery_blocked(&record).await;
                }
                return Err(self.owner_conflict(&record)?);
            };
            let live_lease_id = entry.permit.grant().record().holder().lease_id().to_hex();
            if record.lease_id.as_deref() != Some(live_lease_id.as_str())
                || (matches!(action, Control::Pause) && !self.owner_live(&record)?)
            {
                return Err(self.owner_conflict(&record)?);
            }
            let now = now_ms()?.max(record.run.updated_at_ms);
            if matches!(action, Control::Cancel) && self.admit_record(&record).is_err() {
                let result = entry
                    .lifecycle
                    .cancel_owned_after_admission_loss(
                        run_id,
                        revision,
                        entry.permit.as_ref(),
                        entry.handle.as_ref(),
                        now,
                    )
                    .await?;
                if matches!(result.run.state, RunState::Cancelled | RunState::Failed) {
                    if let Some(lease) = entry.account_lease.as_mut()
                        && let Err(error) = self.complete_account_lease(lease)
                    {
                        self.hand_off_terminal_recovery(run_id, RunFailure::Persistence).await;
                        return Err(error);
                    }
                    live.remove(&run_id);
                    self.queue_notify.notify_one();
                }
                return Ok(result.run);
            }
            if matches!(action, Control::Pause) {
                self.admit_record(&record)?;
            }
            let result = match action {
                Control::Cancel => {
                    entry
                        .lifecycle
                        .cancel(
                            run_id,
                            revision,
                            entry.permit.as_ref(),
                            Some(entry.handle.as_ref()),
                            now,
                        )
                        .await?
                }
                Control::Pause => {
                    entry
                        .lifecycle
                        .pause(
                            run_id,
                            revision,
                            entry.permit.as_ref(),
                            Some(entry.handle.as_ref()),
                            now,
                        )
                        .await?
                }
            };
            if result.run.state == RunState::Paused {
                let proof = entry
                    .lifecycle
                    .stop(run_id, result.run.revision, entry.permit.as_ref(), entry.handle.as_ref())
                    .await?;
                if !proof.confirmed() {
                    return Err(run_error(AgentRunError::StopUnconfirmed {
                        run_id: run_id.to_hex(),
                    }));
                }
                self.paused_proofs.lock().await.insert(run_id, proof);
                if let Some(lease) = entry.account_lease.as_mut() {
                    lease.release()?;
                }
                live.remove(&run_id);
                self.queue_notify.notify_one();
                return Ok(result.run);
            }
            if matches!(result.run.state, RunState::Cancelled | RunState::Failed) {
                if let Some(lease) = entry.account_lease.as_mut()
                    && let Err(error) = self.complete_account_lease(lease)
                {
                    self.hand_off_terminal_recovery(run_id, RunFailure::Persistence).await;
                    return Err(error);
                }
                let cleaned = cleanup_live(entry.lifecycle.as_ref(), entry, &result).await?;
                live.remove(&run_id);
                self.queue_notify.notify_one();
                return Ok(cleaned.run);
            }
            return Ok(result.run);
        }
        self.admit_record(&record)?;
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let common = PathBuf::from(&record.run.repository_id);
        let scope = Arc::clone(&self.scope);
        let store = Arc::clone(&self.store);
        let leases = Arc::clone(&self.leases);
        let task_ref = record.task_ref.clone();
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        let controlled = self
            .scheduler
            .run_mutation(
                MutationInterruption::Unsupported,
                Some(common.clone()),
                Some(crate::jobs::named_job_for_scope(
                    &format!("agent-run-control-{run_id}"),
                    &common,
                )?),
                move |job| {
                    let admission = Arc::new(scope.admit(&path)?);
                    job.checkpoint()?;
                    let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
                    let repository_path = path.to_str().ok_or_else(persistence)?;
                    let worktree_path = agent_worktree_path(repository_path, run_id)?;
                    let owner = format!("{RUN_OWNER_PREFIX}{run_id}");
                    let permit = gate
                        .acquire_run_lease(
                            Arc::clone(&admission),
                            &owner,
                            &task_ref,
                            &worktree_path,
                        )
                        .map_err(map_lease_conflict)?;
                    let publication = permit
                        .enter_publication()
                        .map_err(|error| map_lease_conflict(map_lease_error(&admission, error)))?;
                    publication
                        .checkpoint()
                        .map_err(|error| map_lease_conflict(map_lease_error(&admission, error)))?;
                    job.checkpoint()?;
                    let controlled =
                        apply_control(&runtime, store.as_ref(), run_id, revision, action)?;
                    job.checkpoint()?;
                    publication
                        .checkpoint()
                        .map_err(|error| map_lease_conflict(map_lease_error(&admission, error)))?;
                    publication
                        .release()
                        .map_err(|error| map_lease_conflict(map_lease_error(&admission, error)))?;
                    permit.release().map_err(|error| map_lease_error(&admission, error))?;
                    Ok(controlled)
                },
            )
            .await?;
        if matches!(action, Control::Cancel)
            && record.run.state == RunState::WaitingForAccount
            && controlled.state == RunState::Cancelled
        {
            if let Some(pool) = self.current_account_pool()? {
                pool.cancel(run_id)?;
            }
            let cleaned = self.cleanup_paused_cancel(&record).await?;
            self.queue_notify.notify_one();
            return Ok(cleaned);
        }
        if matches!(action, Control::Cancel)
            && matches!(record.run.state, RunState::Idle | RunState::Paused)
            && controlled.state == RunState::Cancelled
        {
            let cleaned = self.cleanup_paused_cancel(&record).await?;
            self.queue_notify.notify_one();
            return Ok(cleaned);
        }
        if matches!(action, Control::Cancel) {
            self.queue_notify.notify_one();
        }
        Ok(controlled)
    }

    async fn cleanup_paused_cancel(&self, paused: &AgentRunRecord) -> Result<AgentRun> {
        let run_id = paused.run.run_id;
        let current = self.store.get_agent_run(run_id).await?;
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&current.run.repository_id))?;
        let admission = Arc::new(self.scope.admit(&path)?);
        let repository_path = path.to_str().ok_or_else(persistence)?.to_owned();
        let worktree_path = agent_worktree_path(&repository_path, run_id)?;
        let owner = format!("{RUN_OWNER_PREFIX}{run_id}");
        let gate = LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases));
        let permit = Arc::new(
            gate.acquire_run_lease(admission, &owner, &current.task_ref, &worktree_path)
                .map_err(map_lease_conflict)?,
        );
        let proof = self.paused_proofs.lock().await.get(&run_id).cloned();
        let Some(proof) = proof else {
            let retained = transition_record_async(
                self.store.as_ref(),
                &current,
                RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
            )
            .await?;
            return Ok(retained);
        };
        let lifecycle = self
            .backend
            .borrow()
            .lifecycle_for(current.run.required_isolation)
            .ok_or_else(isolation_unavailable)?;
        let cleaned = lifecycle
            .cleanup(
                run_id,
                current.run.revision,
                RepositoryLeaseScope { repository_path: &repository_path, permit: &permit },
                proof,
                now_ms()?.max(current.run.updated_at_ms),
            )
            .await?;
        self.paused_proofs.lock().await.remove(&run_id);
        Ok(cleaned.run)
    }
}

pub async fn validate_runner_output(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
) -> Result<AgentRunOutput> {
    validate_runner_output_with_limit(run_id, stream, false, false, None)
        .await
        .and_then(|(output, _, _, _)| output)
}

pub fn validate_egress_denial_host(host: &EgressHost) -> Result<()> {
    let value = host.as_str();
    let ip = value.trim_start_matches('[').trim_end_matches(']');
    let valid_domain = value.split('.').all(|label| {
        !label.is_empty()
            && label.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && label.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    if value != INVALID_EGRESS_HOST && ip.parse::<std::net::IpAddr>().is_err() && !valid_domain {
        return Err(Error::invalid_agent_run(InvalidRequestSite::EgressHostInvalid));
    }
    Ok(())
}

pub async fn record_egress_denial(
    store: Arc<SqlStore>,
    run_id: AgentRunId,
    host: &EgressHost,
    reason: EgressDenyReason,
) -> Result<()> {
    validate_egress_denial_host(host)?;
    let port = if host.as_str() == INVALID_EGRESS_HOST { None } else { Some(EGRESS_HTTPS_PORT) };
    for _ in 0..EGRESS_EVENT_TRANSITION_RETRIES {
        let current = store.get_agent_run(run_id).await?;
        if current.run.state != RunState::Running {
            return Ok(());
        }
        let now = now_ms()?.max(current.run.updated_at_ms);
        let (next, step) = apply_run_transition(&current, &RunTransition::EgressDenied, now)?;
        match store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                next,
                step,
                AgentEgressDenialRecordInput {
                    host: host.as_str().to_owned(),
                    port,
                    reason,
                    seen_at_ms: now,
                },
            )
            .await
        {
            Ok(()) => return Ok(()),
            Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {}
            Err(error) => return Err(error),
        }
    }
    Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }))
}

pub async fn record_egress_allowed(
    store: Arc<SqlStore>,
    run_id: AgentRunId,
    host: &EgressHost,
    status: u16,
    elapsed_ms: u64,
) -> Result<()> {
    validate_egress_denial_host(host)?;
    store
        .record_agent_egress_allowed(
            run_id,
            AgentEgressAllowedRecordInput {
                host: host.as_str().to_owned(),
                status,
                elapsed_ms,
                observed_at_ms: now_ms()?,
            },
        )
        .await
}

type OutputCheck = std::result::Result<(), AgentRunOutputInvalidCause>;

fn append_output_tail(
    run_id: AgentRunId,
    tail: &mut Vec<u8>,
    bytes: &[u8],
    dropped: &mut u64,
    partial_line: &mut ToolTextCredentialPrefix,
) -> Result<()> {
    tail.extend_from_slice(bytes);
    if tail.len() > MAX_AGENT_RUN_TEXT_BYTES {
        let excess = tail.len() - MAX_AGENT_RUN_TEXT_BYTES;
        partial_line.observe(&tail[..excess]);
        tail.drain(..excess);
        let excess = u64::try_from(excess)
            .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
        *dropped = dropped
            .checked_add(excess)
            .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
    }
    Ok(())
}

fn aligned_cli_tail(tail: &[u8], partial_line: bool) -> (&[u8], u64) {
    if !partial_line {
        return (tail, 0);
    }
    match tail.iter().position(|byte| *byte == b'\n') {
        Some(position) => (&tail[position + 1..], (position + 1) as u64),
        None => (tail, 0),
    }
}

fn lossy_source_offset(source: &[u8], decoded_offset: usize) -> usize {
    let mut decoded = 0;
    let mut offset = 0;
    for chunk in source.utf8_chunks() {
        if decoded_offset <= decoded + chunk.valid().len() {
            return offset + decoded_offset - decoded;
        }
        decoded += chunk.valid().len();
        offset += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            decoded += char::REPLACEMENT_CHARACTER.len_utf8();
            offset += chunk.invalid().len();
        }
    }
    offset
}

fn sanitized_character(character: char) -> char {
    if character.is_control() && !matches!(character, '\n' | '\t') { ' ' } else { character }
}

fn retained_source_start(run_id: AgentRunId, source: &[u8], budget: usize) -> Result<usize> {
    let mut boundaries = Vec::new();
    let mut source_offset = 0;
    let mut encoded_len = 0;
    for chunk in source.utf8_chunks() {
        for character in chunk.valid().chars() {
            source_offset += character.len_utf8();
            encoded_len += sanitized_character(character).len_utf8();
            boundaries.push((source_offset, encoded_len));
        }
        if !chunk.invalid().is_empty() {
            source_offset += chunk.invalid().len();
            encoded_len += char::REPLACEMENT_CHARACTER.len_utf8();
            boundaries.push((source_offset, encoded_len));
        }
    }
    if source.len() <= budget && encoded_len <= budget {
        return Ok(0);
    }
    boundaries
        .into_iter()
        .find(|(offset, encoded)| {
            source.len() - offset <= budget && encoded_len - encoded <= budget
        })
        .map(|(offset, _)| offset)
        .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))
}

struct FailedOutputLine {
    text: String,
    retained_source_len: usize,
    replaced_control_characters: u64,
    exhausted: bool,
}

fn failed_output_line(
    run_id: AgentRunId,
    source: &[u8],
    budget: usize,
    sensitive: bool,
    remove_usage: bool,
) -> Result<FailedOutputLine> {
    let newline = source.ends_with(b"\n");
    let record = if newline { &source[..source.len() - 1] } else { source };
    let redaction = redact_output_record(record, remove_usage);
    let (rewritten, cut) = if sensitive {
        (None, Some(0))
    } else {
        match redaction {
            RedactedOutputRecord::Json { text, redacted } => (redacted.then_some(text), None),
            RedactedOutputRecord::Text { cut, .. } => (None, cut),
        }
    };
    let rewritten = rewritten.filter(|text| text.as_bytes() != record);
    let record = match &rewritten {
        Some(text) => text.as_bytes(),
        None => record,
    };
    let marker_len = if cut.is_some() { TOOL_TEXT_REDACTION.len() } else { 0 };
    let reserved = marker_len + usize::from(newline);
    if reserved > budget {
        return Ok(FailedOutputLine {
            text: String::new(),
            retained_source_len: 0,
            replaced_control_characters: 0,
            exhausted: true,
        });
    }
    let prefix_end = cut.map_or(record.len(), |cut| lossy_source_offset(record, cut));
    let prefix = &record[..prefix_end];
    let start = retained_source_start(run_id, prefix, budget - reserved)?;
    let retained = &prefix[start..];
    let mut replaced_control_characters = 0;
    let mut text: String = String::from_utf8_lossy(retained)
        .chars()
        .map(|character| {
            let sanitized = sanitized_character(character);
            replaced_control_characters += u64::from(sanitized != character);
            sanitized
        })
        .collect();
    if cut.is_some() {
        text.push_str(TOOL_TEXT_REDACTION);
    }
    let mut retained_source_len = if rewritten.is_some() { 0 } else { retained.len() };
    if newline {
        text.push('\n');
        retained_source_len += 1;
    }
    if !text.trim().is_empty() && BoundedText::new(text.clone()).is_err() {
        text = TOOL_TEXT_REDACTION.to_owned();
        retained_source_len = 0;
        if text.len() > budget {
            text.clear();
        }
    }
    if text.as_bytes() == source {
        retained_source_len = source.len();
    }
    Ok(FailedOutputLine {
        text,
        retained_source_len,
        replaced_control_characters,
        exhausted: start > 0,
    })
}

fn bounded_failed_output(
    run_id: AgentRunId,
    stdout: &[u8],
    stderr: &[u8],
    dropped: u64,
    strict_cli_records: bool,
    stdout_sensitive: bool,
    stderr_sensitive: bool,
) -> Result<AgentRunOutput> {
    if stdout.is_empty() && stderr.is_empty() && dropped == 0 {
        return Err(run_error(AgentRunError::NoOutput { run_id: run_id.to_hex() }));
    }
    let source_len = dropped
        .checked_add(stdout.len() as u64)
        .and_then(|count| count.checked_add(stderr.len() as u64))
        .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
    let mut lines = Vec::new();
    let mut budget = MAX_AGENT_RUN_TEXT_BYTES;
    let mut retained_source_len = 0_u64;
    let mut replaced_control_characters = 0_u64;
    for (source, sensitive, remove_usage) in
        [(stderr, stderr_sensitive, false), (stdout, stdout_sensitive, true)]
    {
        let records: Vec<_> = source.split_inclusive(|byte| *byte == b'\n').collect();
        for (index, record) in records.into_iter().enumerate().rev() {
            if budget == 0 {
                break;
            }
            let line = failed_output_line(
                run_id,
                record,
                budget,
                sensitive && index == 0,
                strict_cli_records && remove_usage,
            )?;
            if line.text.is_empty() && !record.is_empty() {
                budget = 0;
                break;
            }
            budget = if line.exhausted { 0 } else { budget - line.text.len() };
            retained_source_len += line.retained_source_len as u64;
            replaced_control_characters += line.replaced_control_characters;
            lines.push(line.text);
        }
    }
    let mut text = lines.into_iter().rev().collect::<String>();
    if source_len > 0 && text.trim().is_empty() {
        text = TOOL_TEXT_REDACTION.to_owned();
        retained_source_len = 0;
    }
    if BoundedText::new(text.clone()).is_err() {
        text = TOOL_TEXT_REDACTION.to_owned();
        retained_source_len = 0;
    }
    let dropped = source_len
        .checked_sub(retained_source_len)
        .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
    let text = BoundedText::new(text)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::BoundedTextRejected))?;
    let mut output = AgentRunOutput::new(text, Vec::new(), RunTerminal::Failed)?;
    if dropped > 0 || replaced_control_characters > 0 {
        output = output.with_truncation(AgentRunOutputTruncation {
            dropped_bytes: dropped,
            replaced_control_characters,
        });
    }
    Ok(output)
}

fn output_invalid(run_id: AgentRunId, cause: AgentRunOutputInvalidCause) -> Error {
    run_error(AgentRunError::OutputInvalid { run_id: run_id.to_hex(), cause: Box::new(cause) })
}

fn observe_cause(observed: &mut Option<AgentRunOutputInvalidCause>, check: OutputCheck) {
    if observed.is_none() {
        *observed = check.err();
    }
}

fn recoverable_output_cause(cause: &AgentRunOutputInvalidCause) -> bool {
    matches!(
        cause,
        AgentRunOutputInvalidCause::TextBudget
            | AgentRunOutputInvalidCause::StderrBudget
            | AgentRunOutputInvalidCause::StdoutNotUtf8
            | AgentRunOutputInvalidCause::StderrNotUtf8
            | AgentRunOutputInvalidCause::CliRecordMalformed
            | AgentRunOutputInvalidCause::CliRecordRejected { .. }
            | AgentRunOutputInvalidCause::CliRecordTooLarge
            | AgentRunOutputInvalidCause::CliEventUnknown { .. }
    )
}

fn observe_control_cause(
    observed: &mut Option<AgentRunOutputInvalidCause>,
    cause: AgentRunOutputInvalidCause,
) {
    if observed.as_ref().is_none_or(recoverable_output_cause) {
        *observed = Some(cause);
    }
}

fn append_within_text_budget(stdout: &mut Vec<u8>, reserved: usize, bytes: &[u8]) -> OutputCheck {
    let length =
        stdout.len().checked_add(reserved).and_then(|length| length.checked_add(bytes.len()));
    if !length.is_some_and(|length| length <= MAX_AGENT_RUN_TEXT_BYTES) {
        return Err(AgentRunOutputInvalidCause::TextBudget);
    }
    stdout.extend_from_slice(bytes);
    Ok(())
}

fn cli_record_cause(error: &Error, record: &[u8]) -> AgentRunOutputInvalidCause {
    if let Some(sha256) = agents::unknown_cli_event_sha256(error, record) {
        return AgentRunOutputInvalidCause::CliEventUnknown { sha256 };
    }
    if !serde_json::from_slice::<serde_json::Value>(record)
        .is_ok_and(|value| value.get("type").and_then(serde_json::Value::as_str).is_some())
    {
        return AgentRunOutputInvalidCause::CliRecordMalformed;
    }
    if let Error::AgentTooling { reason } = error {
        return AgentRunOutputInvalidCause::CliRecordRejected { rejection: *reason };
    }
    AgentRunOutputInvalidCause::CliRecordMalformed
}

fn push_cli_record(
    sequence: &mut agents::CliRecordSequence,
    record: &[u8],
) -> std::result::Result<agents::CliRecordRetention, AgentRunOutputInvalidCause> {
    std::str::from_utf8(record).map_err(|_| AgentRunOutputInvalidCause::StdoutNotUtf8)?;
    sequence.push(record).map_err(|error| cli_record_cause(&error, record))
}

fn retain_cli_record(
    stdout: &mut Vec<u8>,
    final_message: &mut Option<std::ops::Range<usize>>,
    sequence: &mut agents::CliRecordSequence,
    reserved: usize,
    record: &[u8],
) -> OutputCheck {
    let line = record.trim_ascii();
    if line.is_empty() {
        return Ok(());
    }
    match push_cli_record(sequence, line)? {
        agents::CliRecordRetention::Discardable => Ok(()),
        agents::CliRecordRetention::Required => append_within_text_budget(stdout, reserved, record),
        agents::CliRecordRetention::FinalMessage => {
            if let Some(superseded) = final_message.take() {
                stdout.drain(superseded);
            }
            let start = stdout.len();
            append_within_text_budget(stdout, reserved, record)?;
            *final_message = Some(start..stdout.len());
            Ok(())
        }
    }
}

struct CliRecordBuffer {
    pending: Vec<u8>,
    final_message: Option<std::ops::Range<usize>>,
    sequence: agents::CliRecordSequence,
    compacted: bool,
    failure: Option<AgentRunOutputInvalidCause>,
}

impl CliRecordBuffer {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
            final_message: None,
            sequence: agents::CliRecordSequence::new(),
            compacted: false,
            failure: None,
        }
    }

    fn push(&mut self, stdout: &mut Vec<u8>, reserved: usize, chunk: &[u8]) -> OutputCheck {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        let result = self.push_inner(stdout, reserved, chunk);
        if let Err(failure) = &result {
            self.pending.clear();
            self.failure = Some(failure.clone());
        }
        result
    }

    fn compact(&mut self, stdout: &mut Vec<u8>, reserved: usize) -> OutputCheck {
        if !self.compacted {
            self.compacted = true;
            self.pending = std::mem::take(stdout);
            self.sequence = agents::CliRecordSequence::new();
        }
        self.push(stdout, reserved, &[])
    }

    fn push_inner(&mut self, stdout: &mut Vec<u8>, reserved: usize, chunk: &[u8]) -> OutputCheck {
        if !self.compacted {
            if append_within_text_budget(stdout, reserved, chunk).is_ok() {
                self.pending.extend_from_slice(chunk);
                let mut consumed = 0;
                while let Some(end) =
                    self.pending[consumed..].iter().position(|byte| *byte == b'\n')
                {
                    if end > agents::MAX_CLI_STREAM_EVENT_BYTES {
                        return Err(AgentRunOutputInvalidCause::CliRecordTooLarge);
                    }
                    let next = consumed + end + 1;
                    let line = self.pending[consumed..next].trim_ascii();
                    if !line.is_empty() {
                        push_cli_record(&mut self.sequence, line)?;
                    }
                    consumed = next;
                }
                self.pending.drain(..consumed);
                return Ok(());
            }
            self.compacted = true;
            self.pending = std::mem::take(stdout);
            self.sequence = agents::CliRecordSequence::new();
        }
        self.pending.extend_from_slice(chunk);
        let mut consumed = 0;
        while let Some(end) = self.pending[consumed..].iter().position(|byte| *byte == b'\n') {
            if end > agents::MAX_CLI_STREAM_EVENT_BYTES {
                return Err(AgentRunOutputInvalidCause::CliRecordTooLarge);
            }
            let next = consumed + end + 1;
            retain_cli_record(
                stdout,
                &mut self.final_message,
                &mut self.sequence,
                reserved,
                &self.pending[consumed..next],
            )?;
            consumed = next;
        }
        self.pending.drain(..consumed);
        if self.pending.len() > agents::MAX_CLI_STREAM_EVENT_BYTES {
            return Err(AgentRunOutputInvalidCause::CliRecordTooLarge);
        }
        Ok(())
    }

    fn finish(&mut self, stdout: &mut Vec<u8>, reserved: usize, interrupted: bool) -> OutputCheck {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        let record = std::mem::take(&mut self.pending);
        if record.is_empty() {
            return Ok(());
        }
        if !self.compacted {
            if !interrupted {
                let line = record.trim_ascii();
                if !line.is_empty() {
                    push_cli_record(&mut self.sequence, line)?;
                }
            }
            return Ok(());
        }
        if interrupted {
            return append_within_text_budget(stdout, reserved, &record);
        }
        retain_cli_record(stdout, &mut self.final_message, &mut self.sequence, reserved, &record)
    }
}

enum RedactedOutputRecord {
    Json { text: String, redacted: bool },
    Text { cut: Option<usize>, malformed_json: bool },
}

fn redact_json_output(value: &mut serde_json::Value, remove_usage: bool) {
    match value {
        serde_json::Value::Object(object) => {
            object.retain(|key, _| {
                !is_cli_session_key(key)
                    && !(remove_usage && key.eq_ignore_ascii_case(CLI_USAGE_FIELD))
            });
            for (key, value) in object {
                if is_tool_credential_key(key) {
                    *value = serde_json::Value::String(TOOL_TEXT_REDACTION.to_owned());
                } else {
                    redact_json_output(value, remove_usage);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                redact_json_output(value, remove_usage);
            }
        }
        serde_json::Value::String(text) => {
            *text = text.split('\n').map(redact_credentials).collect::<Vec<_>>().join("\n");
        }
        _ => {}
    }
}

fn redact_output_record(record: &[u8], remove_usage: bool) -> RedactedOutputRecord {
    match serde_json::from_slice::<serde_json::Value>(record) {
        Ok(mut value) => {
            let original = value.to_string();
            redact_json_output(&mut value, remove_usage);
            let text = value.to_string();
            let redacted = text != original
                || record.contains(&b'\\')
                || credential_cut(&String::from_utf8_lossy(record)).is_some();
            RedactedOutputRecord::Json { text, redacted }
        }
        Err(_) => {
            let text = String::from_utf8_lossy(record);
            let malformed_json = text.trim_start().starts_with(['{', '[', '"']);
            let cut = credential_cut(&text);
            RedactedOutputRecord::Text {
                cut: if malformed_json { Some(0) } else { cut },
                malformed_json,
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PlainTextLines {
    Reject,
    Redact,
    PassThrough,
}

fn redact_cli_metadata(
    run_id: AgentRunId,
    text: &str,
    remove_usage: bool,
    plain_text: PlainTextLines,
) -> Result<String> {
    let mut redacted = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let record = line.trim_end_matches('\n');
        match redact_output_record(record.as_bytes(), remove_usage) {
            RedactedOutputRecord::Json { text, redacted: true } => redacted.push_str(&text),
            RedactedOutputRecord::Json { redacted: false, .. } => redacted.push_str(record),
            RedactedOutputRecord::Text { malformed_json: true, .. } => {
                return Err(output_invalid(
                    run_id,
                    AgentRunOutputInvalidCause::SessionRedactionFailed,
                ));
            }
            RedactedOutputRecord::Text { cut: Some(cut), .. } => {
                if matches!(plain_text, PlainTextLines::PassThrough | PlainTextLines::Reject) {
                    return Err(output_invalid(
                        run_id,
                        AgentRunOutputInvalidCause::BoundedTextRejected,
                    ));
                }
                redacted.push_str(&record[..cut]);
                redacted.push_str(TOOL_TEXT_REDACTION);
            }
            RedactedOutputRecord::Text { cut: None, .. } => {
                if matches!(plain_text, PlainTextLines::Reject) {
                    return Err(output_invalid(
                        run_id,
                        AgentRunOutputInvalidCause::SessionRedactionFailed,
                    ));
                }
                redacted.push_str(record);
            }
        }
        if line.ends_with('\n') {
            redacted.push('\n');
        }
    }
    Ok(redacted)
}

pub async fn validate_runner_output_with_limit(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
    observe_cli_limits: bool,
    strict_cli_records: bool,
    egress: Option<Arc<SqlStore>>,
) -> Result<(Result<AgentRunOutput>, Option<LimitSignal>, Option<LimitSignal>, Option<Vec<u8>>)> {
    validate_runner_output_until_stop(
        run_id,
        stream,
        observe_cli_limits,
        strict_cli_records,
        egress,
        OutputStopSignals { stop: None, await_on_interruption: false, pending_inbox_failure: None },
        OutputCapture {
            stderr_tail: None,
            diagnostic_signal: None,
            #[cfg(feature = "test-support")]
            diagnostic_gate: None,
        },
    )
    .await
}

#[cfg(feature = "test-support")]
pub async fn validate_runner_output_with_stop_for_test(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
    stop_output: &AtomicBool,
    stop_output_notify: &Notify,
) -> Result<AgentRunOutput> {
    validate_runner_output_until_stop(
        run_id,
        stream,
        false,
        false,
        None,
        OutputStopSignals {
            stop: Some((stop_output, stop_output_notify)),
            await_on_interruption: false,
            pending_inbox_failure: None,
        },
        OutputCapture { stderr_tail: None, diagnostic_signal: None, diagnostic_gate: None },
    )
    .await
    .and_then(|(output, _, _, _)| output)
}

#[cfg(feature = "test-support")]
pub async fn validate_runner_output_with_stderr_for_test(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
) -> Result<(AgentRunOutput, Option<CliStderrTail>)> {
    let stderr_tail = AsyncMutex::new(Vec::new());
    let (output, _, _, _) = validate_runner_output_until_stop(
        run_id,
        stream,
        false,
        false,
        None,
        OutputStopSignals { stop: None, await_on_interruption: false, pending_inbox_failure: None },
        OutputCapture {
            stderr_tail: Some(&stderr_tail),
            diagnostic_signal: None,
            diagnostic_gate: None,
        },
    )
    .await?;
    Ok((output?, bounded_cli_stderr_tail(&stderr_tail.into_inner())?))
}

struct OutputStopSignals<'a> {
    stop: Option<(&'a AtomicBool, &'a Notify)>,
    await_on_interruption: bool,
    pending_inbox_failure: Option<&'a AtomicBool>,
}

struct OutputCapture<'a> {
    stderr_tail: Option<&'a AsyncMutex<Vec<u8>>>,
    diagnostic_signal: Option<&'a McpHostExitSignal>,
    #[cfg(feature = "test-support")]
    diagnostic_gate: Option<&'a RunGate>,
}

async fn validate_runner_output_until_stop(
    run_id: AgentRunId,
    stream: &mut RunnerOutputStream,
    observe_cli_limits: bool,
    strict_cli_records: bool,
    egress: Option<Arc<SqlStore>>,
    stop_signals: OutputStopSignals<'_>,
    capture: OutputCapture<'_>,
) -> Result<(Result<AgentRunOutput>, Option<LimitSignal>, Option<LimitSignal>, Option<Vec<u8>>)> {
    let OutputStopSignals {
        stop: stop_output,
        await_on_interruption: await_stop_on_interruption,
        pending_inbox_failure: pending_inbox_failure_stop,
    } = stop_signals;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stdout_tail = Vec::new();
    let mut stderr_tail = Vec::new();
    let mut stdout_tail_dropped = 0_u64;
    let mut stderr_tail_dropped = 0_u64;
    let mut stdout_partial_line = ToolTextCredentialPrefix::default();
    let mut stderr_partial_line = ToolTextCredentialPrefix::default();
    let mut cli_records = CliRecordBuffer::new();
    let mut invalid: Option<AgentRunOutputInvalidCause> = None;
    let mut diagnostic_lines = Vec::new();
    let mut interrupted = false;
    let terminal = loop {
        let next = if let Some((stop_flag, stop_notify)) = stop_output {
            let stopped = stop_notify.notified();
            tokio::pin!(stopped);
            stopped.as_mut().enable();
            tokio::select! {
                biased;
                result = stream.recv() => Some(result),
                _ = async {
                    if !stop_flag.load(Ordering::Acquire) {
                        stopped.await;
                    }
                } => None,
            }
        } else {
            Some(stream.recv().await)
        };
        let frame = match next {
            None => {
                if let Some(cause) =
                    invalid.as_ref().filter(|cause| !recoverable_output_cause(cause))
                {
                    return Err(output_invalid(run_id, cause.clone()));
                }
                if stdout_tail.is_empty() && stderr_tail.is_empty() {
                    return Err(run_error(AgentRunError::NoOutput { run_id: run_id.to_hex() }));
                }
                interrupted = true;
                break RunTerminal::Failed;
            }
            Some(Ok(Some(frame))) => frame,
            Some(Ok(None) | Err(Error::AgentRun { reason: AgentRunError::RunnerLost { .. } })) => {
                if let Some(cause) =
                    invalid.as_ref().filter(|cause| !recoverable_output_cause(cause))
                {
                    return Err(output_invalid(run_id, cause.clone()));
                }
                if (!stdout_tail.is_empty() || !stderr_tail.is_empty())
                    && output_stop_observed(stop_output, await_stop_on_interruption).await
                {
                    interrupted = true;
                    break RunTerminal::Failed;
                }
                return Err(run_error(AgentRunError::OutputTerminalMissing {
                    run_id: run_id.to_hex(),
                }));
            }
            Some(Err(error)) => {
                if let Some(cause) = invalid {
                    return Err(output_invalid(run_id, cause));
                }
                if (!stdout_tail.is_empty() || !stderr_tail.is_empty())
                    && output_stop_observed(stop_output, await_stop_on_interruption).await
                {
                    eprintln!("agent output stream interrupted after bounded text: {error}");
                    interrupted = true;
                    break RunTerminal::Failed;
                }
                return Err(error);
            }
        };
        match frame {
            RunnerOutputFrame::Stdout(chunk) => {
                append_output_tail(
                    run_id,
                    &mut stdout_tail,
                    chunk.as_slice(),
                    &mut stdout_tail_dropped,
                    &mut stdout_partial_line,
                )?;
                if let Some(signal) = capture.diagnostic_signal {
                    diagnostic_lines.extend_from_slice(chunk.as_slice());
                    if let Some(last_line_end) =
                        diagnostic_lines.iter().rposition(|byte| *byte == b'\n')
                    {
                        let complete: Vec<u8> = diagnostic_lines.drain(..=last_line_end).collect();
                        if let Ok(lines) = std::str::from_utf8(&complete)
                            && let Some(diagnostic) = last_turn_failed_message(lines)
                        {
                            *signal.diagnostic.lock().await = Some(diagnostic);
                            signal.diagnostic_notify.notify_waiters();
                            #[cfg(feature = "test-support")]
                            if let Some(gate) = capture.diagnostic_gate {
                                gate.reached.notify_one();
                                gate.release.notified().await;
                            }
                        }
                    }
                    if diagnostic_lines.len() > MAX_AGENT_RUN_TEXT_BYTES {
                        diagnostic_lines.clear();
                    }
                }
                let retained = if strict_cli_records {
                    cli_records.push(&mut stdout, stderr.len(), chunk.as_slice())
                } else {
                    append_within_text_budget(&mut stdout, stderr.len(), chunk.as_slice())
                };
                observe_cause(&mut invalid, retained);
            }
            RunnerOutputFrame::Stderr(chunk) => {
                append_output_tail(
                    run_id,
                    &mut stderr_tail,
                    chunk.as_slice(),
                    &mut stderr_tail_dropped,
                    &mut stderr_partial_line,
                )?;
                if let Some(tail) = capture.stderr_tail {
                    let output = bounded_failed_output(
                        run_id,
                        &[],
                        &stderr_tail,
                        stderr_tail_dropped,
                        true,
                        false,
                        stderr_tail_dropped > 0 && stderr_partial_line.sensitive(&stderr_tail),
                    )?;
                    *tail.lock().await = output.text().as_str().as_bytes().to_vec();
                }
                if strict_cli_records
                    && stdout
                        .len()
                        .checked_add(stderr.len())
                        .and_then(|length| length.checked_add(chunk.as_slice().len()))
                        .is_none_or(|length| length > MAX_AGENT_RUN_TEXT_BYTES)
                {
                    observe_cause(&mut invalid, cli_records.compact(&mut stdout, stderr.len()));
                }
                let length = stdout
                    .len()
                    .checked_add(stderr.len())
                    .and_then(|length| length.checked_add(chunk.as_slice().len()));
                if length.is_some_and(|length| length <= MAX_AGENT_RUN_TEXT_BYTES) {
                    stderr.extend_from_slice(chunk.as_slice());
                } else {
                    observe_cause(&mut invalid, Err(AgentRunOutputInvalidCause::StderrBudget));
                }
            }
            RunnerOutputFrame::Control(RunnerControlFrame::OutputTruncated { dropped_bytes }) => {
                if let Some(AgentRunOutputInvalidCause::GuestOutputTruncated {
                    dropped_bytes: observed_bytes,
                }) = invalid.as_mut()
                {
                    *observed_bytes =
                        observed_bytes.checked_add(dropped_bytes).ok_or_else(|| {
                            output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget)
                        })?;
                } else {
                    observe_control_cause(
                        &mut invalid,
                        AgentRunOutputInvalidCause::GuestOutputTruncated { dropped_bytes },
                    );
                }
            }
            RunnerOutputFrame::Control(RunnerControlFrame::OutputFrameLimitExceeded) => {
                observe_control_cause(&mut invalid, AgentRunOutputInvalidCause::FrameLimitExceeded);
            }
            RunnerOutputFrame::Control(RunnerControlFrame::EgressDenied { host, reason }) => {
                validate_egress_denial_host(&host).map_err(|_| {
                    output_invalid(
                        run_id,
                        AgentRunOutputInvalidCause::EgressDenied {
                            host: INVALID_EGRESS_HOST.to_owned(),
                        },
                    )
                })?;
                if let Some(store) = &egress {
                    record_egress_denial(Arc::clone(store), run_id, &host, reason).await?;
                }
                observe_control_cause(
                    &mut invalid,
                    AgentRunOutputInvalidCause::EgressDenied { host: host.as_str().to_owned() },
                );
            }
            RunnerOutputFrame::Control(RunnerControlFrame::EgressAllowed {
                host,
                status,
                elapsed_ms,
            }) => {
                if let Some(store) = &egress {
                    record_egress_allowed(Arc::clone(store), run_id, &host, status, elapsed_ms)
                        .await?;
                }
            }
            RunnerOutputFrame::Terminal(status) => {
                break match status {
                    RunnerLiveness::Exited(RunnerExitEvidence::Process(
                        WorkerOutcome::Exited { code: SUCCESS_PROCESS_EXIT_CODE },
                    ))
                    | RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                        code: SUCCESS_GUEST_EXIT_CODE,
                    })) => RunTerminal::Completed,
                    RunnerLiveness::Exited(RunnerExitEvidence::Process(_))
                    | RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(_)) => RunTerminal::Failed,
                    RunnerLiveness::Fenced => {
                        if pending_inbox_failure_stop
                            .is_some_and(|pending| pending.load(Ordering::Acquire))
                            && output_stop_observed(stop_output, await_stop_on_interruption).await
                        {
                            RunTerminal::Failed
                        } else {
                            RunTerminal::Cancelled
                        }
                    }
                    RunnerLiveness::Alive | RunnerLiveness::Unknown => {
                        return Err(run_error(AgentRunError::OutputTerminalMissing {
                            run_id: run_id.to_hex(),
                        }));
                    }
                };
            }
        }
    };
    let partial_cli_metadata_sensitive = strict_cli_records
        && stdout_partial_line.has_partial_line()
        && !stdout_tail.contains(&b'\n')
        && (cli_records.pending.is_empty()
            || match redact_output_record(&cli_records.pending, true) {
                RedactedOutputRecord::Json { redacted, .. } => redacted,
                RedactedOutputRecord::Text { cut, .. } => cut.is_some(),
            });
    observe_cause(&mut invalid, cli_records.finish(&mut stdout, stderr.len(), interrupted));
    let terminal = if interrupted { RunTerminal::Failed } else { terminal };
    let invalid_utf8 =
        std::str::from_utf8(&stdout).is_err() || std::str::from_utf8(&stderr).is_err();
    if terminal == RunTerminal::Failed && invalid.as_ref().is_none_or(recoverable_output_cause) {
        let (stdout_tail, stdout_alignment) = if strict_cli_records {
            aligned_cli_tail(&stdout_tail, stdout_partial_line.has_partial_line())
        } else {
            (&stdout_tail[..], 0)
        };
        let dropped = stdout_tail_dropped
            .checked_add(stderr_tail_dropped)
            .and_then(|count| count.checked_add(stdout_alignment))
            .ok_or_else(|| output_invalid(run_id, AgentRunOutputInvalidCause::TextBudget))?;
        let (observed, terminal_signal, raw) = if invalid.is_none() && !invalid_utf8 {
            match observed_cli_limit_signals(
                run_id,
                &stdout,
                observe_cli_limits && !interrupted,
                strict_cli_records,
            ) {
                Ok((observed, terminal_signal)) => {
                    let raw = (strict_cli_records && !interrupted).then_some(stdout);
                    (observed, terminal_signal, raw)
                }
                Err(error) => {
                    eprintln!("failed CLI output has invalid limit telemetry: {error}");
                    (None, None, None)
                }
            }
        } else {
            (None, None, None)
        };
        return Ok((
            bounded_failed_output(
                run_id,
                stdout_tail,
                &stderr_tail,
                dropped,
                strict_cli_records,
                partial_cli_metadata_sensitive
                    || (stdout_alignment == 0
                        && stdout_tail_dropped > 0
                        && stdout_partial_line.sensitive(stdout_tail)),
                stderr_tail_dropped > 0 && stderr_partial_line.sensitive(&stderr_tail),
            ),
            observed,
            terminal_signal,
            raw,
        ));
    }
    if let Some(cause) = invalid {
        return Ok((Err(output_invalid(run_id, cause)), None, None, None));
    }
    let stdout = String::from_utf8(stdout)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::StdoutNotUtf8))?;
    let stderr = String::from_utf8(stderr)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::StderrNotUtf8))?;
    let (observed, terminal_signal) = observed_cli_limit_signals(
        run_id,
        stdout.as_bytes(),
        observe_cli_limits && !interrupted,
        strict_cli_records,
    )?;
    let raw_cli_output = (strict_cli_records && !interrupted).then(|| stdout.as_bytes().to_vec());
    let text = if strict_cli_records {
        redact_cli_metadata(run_id, &stdout, true, PlainTextLines::Reject)?
            + &redact_cli_metadata(run_id, &stderr, false, PlainTextLines::Redact)?
    } else {
        redact_cli_metadata(run_id, &stdout, false, PlainTextLines::PassThrough)? + &stderr
    };
    let output = BoundedText::new(text)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::BoundedTextRejected))
        .and_then(|text| AgentRunOutput::new(text, Vec::new(), terminal));

    Ok((output, observed, terminal_signal, raw_cli_output))
}

fn observed_cli_limit_signals(
    run_id: AgentRunId,
    stdout: &[u8],
    observe_cli_limits: bool,
    strict_cli_records: bool,
) -> Result<(Option<LimitSignal>, Option<LimitSignal>)> {
    if !observe_cli_limits {
        return Ok((None, None));
    }
    let text = std::str::from_utf8(stdout)
        .map_err(|_| output_invalid(run_id, AgentRunOutputInvalidCause::StdoutNotUtf8))?;
    let observed = agents::limit_signal_from_cli_output(stdout)?;
    let terminal = match text.lines().rev().find(|line| {
        let record = line.trim();
        !record.is_empty() && (strict_cli_records || record.starts_with('{'))
    }) {
        Some(last_record) => agents::terminal_limit_signal_from_cli_output(last_record.as_bytes())?,
        None => None,
    };
    Ok((observed, terminal))
}

async fn output_stop_observed(
    stop_output: Option<(&AtomicBool, &Notify)>,
    await_stop_on_interruption: bool,
) -> bool {
    let Some((stop_flag, stop_notify)) = stop_output else {
        return false;
    };
    if stop_flag.load(Ordering::Acquire) {
        return true;
    }
    if !await_stop_on_interruption {
        return false;
    }
    let notified = stop_notify.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if stop_flag.load(Ordering::Acquire) {
        return true;
    }
    tokio::time::timeout(INBOX_OUTPUT_SETTLEMENT_TIMEOUT, notified).await.is_ok()
        && stop_flag.load(Ordering::Acquire)
}

#[derive(Clone, Copy)]
enum Control {
    Cancel,
    Pause,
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
    #[cfg(feature = "test-support")]
    services.state_notify.notify_waiters();
    services.queue_notify.notify_one();
    released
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
    let intent = transition_record(
        runtime,
        store,
        &current,
        match action {
            Control::Cancel => RunTransition::CancelRequested,
            Control::Pause => RunTransition::PauseRequested,
        },
    )?;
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
        Control::Cancel | Control::Pause => {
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
    let now = now_ms()?.max(record.run.updated_at_ms);
    let (next, step) = apply_run_transition(record, &transition, now)?;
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
                && (record.run.required_isolation != IsolationClass::MicroVm
                    || unsettled_microvm_runs.contains(&record.run.run_id)))
                && record.owner_instance_id.is_some()
            {
                if !in_flight_admissions.contains(&record.run.run_id) {
                    total = total.checked_add(1).ok_or_else(persistence)?;
                }
                if repository.is_none()
                    && record.run.repository_id == candidate.repository_id
                    && !(candidate.kind == RunKind::Author
                        && candidate.required_isolation == IsolationClass::MicroVm
                        && record.run.kind == RunKind::Author
                        && record.run.required_isolation == IsolationClass::MicroVm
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
    match git_engine::repository_metadata(text) {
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
        Error::AgentRun { reason: AgentRunError::EnvironmentOverlayUnavailable } => {
            RunTransition::Failed(RunFailure::EnvironmentOverlayUnavailable)
        }
        Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } } => {
            RunTransition::Failed(RunFailure::WorktreeChanged)
        }
        Error::AgentRun { reason: AgentRunError::ModelRequired } => {
            RunTransition::Failed(RunFailure::ModelRequired)
        }
        Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed } => {
            RunTransition::Failed(RunFailure::SubscriptionRefreshFailed)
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
        _ => RunTransition::Failed(RunFailure::RunnerLost),
    }
}

fn tooling_run_failure(reason: AgentToolingRejection) -> RunFailure {
    match reason {
        AgentToolingRejection::Denied => RunFailure::ToolDenied,
        AgentToolingRejection::StaleGrant => RunFailure::ToolStaleGrant,
        AgentToolingRejection::TimedOut => RunFailure::ToolTimedOut,
        AgentToolingRejection::Cancelled => RunFailure::ToolCancelled,
        AgentToolingRejection::RejectedResult => RunFailure::ToolResultRejected,
        AgentToolingRejection::PathRejected => RunFailure::ToolPathRejected,
        AgentToolingRejection::ModelRejected => RunFailure::ModelRejected,
        AgentToolingRejection::ModelUnavailable => RunFailure::ModelUnavailable,
        AgentToolingRejection::LimitExceeded => RunFailure::ToolLimitExceeded,
        AgentToolingRejection::ProtocolRejected => RunFailure::ToolProtocolRejected,
        AgentToolingRejection::StreamRejected { .. } => RunFailure::ToolStreamRejected,
        AgentToolingRejection::ServerActivationRejected => RunFailure::ToolServerActivationRejected,
        AgentToolingRejection::ServerLaunchRejected => RunFailure::ToolServerLaunchRejected,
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

fn run_state_name(state: RunState) -> &'static str {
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
