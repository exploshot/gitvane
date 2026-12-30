use super::*;
use shared_types::agent_bus::{BusMcpTool, INBOX_LIST_TOOL_NAME, MCP_SERVER_NAME};

pub(super) fn inbox_wake_input(model: ModelField, tool: AccountToolKind) -> Result<AgentRunInput> {
    let prompt = match tool {
        AccountToolKind::Antigravity => antigravity_wake_prompt(),
        AccountToolKind::ClaudeCode | AccountToolKind::Codex => INBOX_WAKE_PROMPT.to_owned(),
    };
    Ok(AgentRunInput::new(BoundedText::new(prompt)?, Vec::new())?.with_provider_model(model))
}

fn antigravity_wake_prompt() -> String {
    let tools = BusMcpTool::ALL.map(described_tool).join("; ");
    format!(
        "Call the tool {INBOX_LIST_TOOL_NAME} of the MCP server {MCP_SERVER_NAME} to read pending \
         inbox messages, then handle them according to your existing task instructions. The \
         server's inbox tools and their arguments: {tools}. The tool description files cannot be \
         read and are not needed."
    )
}

fn described_tool(tool: BusMcpTool) -> String {
    format!(
        "{} (required: {}; optional: {})",
        tool.name(),
        described_arguments(tool.required_arguments()),
        described_arguments(tool.optional_arguments())
    )
}

fn described_arguments(arguments: &[&str]) -> String {
    if arguments.is_empty() {
        return "none".to_owned();
    }
    arguments
        .iter()
        .map(|argument| format!("{argument} {}", BusMcpTool::argument_type(argument)))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug)]
pub(super) enum DoorbellOutcome {
    Delivered,
    RunEnded,
    Failed(RunFailure),
}

pub(super) struct McpHostExitSignal {
    pub(super) ended: AtomicBool,
    pub(super) relay_exited: AtomicBool,
    pub(super) relay_attached: watch::Sender<Option<tokio::time::Instant>>,
    pub(super) relay_closed: Arc<RelayExitSignal>,
    pub(super) setup_failed: AtomicBool,
    pub(super) stderr_tail: Arc<AsyncMutex<Vec<u8>>>,
    pub(super) transport_cause: Arc<AsyncMutex<Option<Vec<u8>>>>,
    pub(super) diagnostic: AsyncMutex<Option<CliExitDiagnostic>>,
    pub(super) diagnostic_ready: AtomicBool,
    pub(super) diagnostic_notify: Notify,
    pub(super) notify: Notify,
}

impl McpHostExitSignal {
    pub(super) fn mark(&self, relay_exited: bool) {
        self.relay_exited.store(relay_exited, Ordering::Release);
        self.ended.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub(super) fn mark_setup_failed(&self) {
        self.setup_failed.store(true, Ordering::Release);
        self.mark(false);
    }
}

pub(super) async fn retain_mcp_transport_cause(signal: &McpHostExitSignal, error: &Error) {
    *signal.transport_cause.lock().await = Some(error.to_string().into_bytes());
}

pub(super) enum InboxWorkerOutcome {
    Finished,
    Failed(RunFailure),
    TerminalError(Error),
}

pub(super) async fn mcp_host_resolution(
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
                | GuestExit::ModelKeyRefused { .. }
        ))
    ) {
        return Ok(Some(DoorbellOutcome::RunEnded));
    }
    if let Some(failure) = guest_exit_failure(handle, signal, &liveness).await? {
        return Ok(Some(DoorbellOutcome::Failed(failure)));
    }
    Ok(Some(DoorbellOutcome::Failed(relay_failure_for_liveness(signal, &liveness))))
}

pub(super) async fn expired_doorbell_outcome(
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

pub(super) struct DoorbellProgress {
    pub(super) attempts: u64,
    pub(super) first_attempt: Option<tokio::time::Instant>,
    pub(super) last_error: Option<Error>,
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

pub(super) fn doorbell_deadline(
    first_attempt: tokio::time::Instant,
    attached_at: Option<tokio::time::Instant>,
) -> tokio::time::Instant {
    match attached_at {
        Some(attached_at) => attached_at.max(first_attempt) + INBOX_RELAY_BIND_WINDOW,
        None => first_attempt + INBOX_RELAY_ATTACH_WINDOW,
    }
}

pub(super) fn doorbell_deadline_passed(
    first_attempt: Option<tokio::time::Instant>,
    signal: &McpHostExitSignal,
) -> bool {
    first_attempt.is_some_and(|first_attempt| {
        tokio::time::Instant::now()
            >= doorbell_deadline(first_attempt, *signal.relay_attached.borrow())
    })
}

pub(super) async fn doorbell_deadline_elapsed(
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

pub(super) async fn send_inbox_doorbell_live(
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

pub(super) async fn deliver_inbox_doorbell(
    handle: &RunHandle,
    mcp_host_exit: &McpHostExitSignal,
    fence: RepositoryLeaseFence,
    revision: u64,
    progress: &mut DoorbellProgress,
) -> Result<DoorbellOutcome> {
    let mut next_attempt = tokio::time::Instant::now();
    progress.first_attempt.get_or_insert(next_attempt);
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
                    handle.send_inbox_doorbell(fence, revision).await
                }
            } => {
                progress.attempts += 1;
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

pub(super) async fn relay_bind_deadline_outcome(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<DoorbellOutcome> {
    let outcome =
        expired_doorbell_outcome(handle, signal, RunFailure::InboxRelayUnavailable).await?;
    if matches!(&outcome, DoorbellOutcome::RunEnded)
        && matches!(
            handle.inspect_micro_vm().await?,
            RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                GuestExit::SubscriptionRefreshFailed | GuestExit::ModelKeyRefused { .. }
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

pub(super) async fn terminal_doorbell_outcome(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<DoorbellOutcome> {
    let liveness = handle.inspect_micro_vm().await?;
    if matches!(
        &liveness,
        RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
            GuestExit::Code { code: SUCCESS_GUEST_EXIT_CODE }
                | GuestExit::SubscriptionRefreshFailed
                | GuestExit::ModelKeyRefused { .. }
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

pub(super) async fn settled_terminal_doorbell_outcome(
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

pub(super) async fn terminal_inbox_failure(
    handle: &RunHandle,
    signal: &McpHostExitSignal,
) -> Result<Option<RunFailure>> {
    match settled_terminal_doorbell_outcome(handle, signal).await? {
        DoorbellOutcome::Failed(failure) => Ok(Some(failure)),
        DoorbellOutcome::RunEnded => Ok(None),
        DoorbellOutcome::Delivered => Err(persistence()),
    }
}

pub(super) fn relay_closed(signal: &McpHostExitSignal) -> bool {
    signal.relay_closed.reason().is_some()
}

pub(super) fn relay_end_evidence(signal: &McpHostExitSignal) -> bool {
    signal.relay_exited.load(Ordering::Acquire) || relay_closed(signal)
}

pub(super) fn mcp_host_ends_retry(signal: &McpHostExitSignal) -> bool {
    signal.ended.load(Ordering::Acquire)
        && (relay_end_evidence(signal) || signal.setup_failed.load(Ordering::Acquire))
}

pub(super) fn relay_failure(signal: &McpHostExitSignal) -> RunFailure {
    if relay_end_evidence(signal) {
        RunFailure::InboxRelayExited { reason: signal.relay_closed.reason() }
    } else {
        RunFailure::InboxRelayUnavailable
    }
}

pub(super) fn relay_failure_for_liveness(
    signal: &McpHostExitSignal,
    liveness: &RunnerLiveness,
) -> RunFailure {
    match liveness {
        RunnerLiveness::Alive => relay_failure(signal),
        RunnerLiveness::Exited(exit) => exit.run_failure(),
        RunnerLiveness::Fenced | RunnerLiveness::Unknown => RunFailure::RunnerLost,
    }
}

pub(super) async fn guest_exit_failure(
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

pub(super) fn finish_inbox_subscription(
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

pub(super) fn inbox_run_failure(error: &Error) -> RunFailure {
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

pub(super) fn relay_not_bound(error: &Error) -> bool {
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
