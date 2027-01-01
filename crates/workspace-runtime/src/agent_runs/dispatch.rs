use crate::automatic_review::{automatic_review_tools, is_automatic_review};

use super::*;
use crate::repository_servers;

const OPEN_RUN_DIRECTORY_OPERATION: &str = "open_agent_run_directory";

impl RunServices {
    pub(super) async fn dispatch(
        &self,
        run: AgentRun,
        mut launch: agents::GuestRunLaunch,
        mut grant: RunGrant,
        account_lease: Option<AccountLeaseGuard>,
        lane_launch: Option<agents::PreparedLaneLaunch>,
    ) -> Result<AgentRun> {
        launch.limits.max_runtime = std::time::Duration::from_secs(
            crate::operational_settings::app_settings(self.store.as_ref())?
                .sandboxing
                .runtime_seconds,
        );
        let backend = self.select_backend(run.required_isolation)?;
        let run_id = run.run_id;

        self.preparing.lock().map_err(|_| persistence())?.insert(run_id, grant.cancel.clone());
        let result = Box::pin(self.dispatch_with_permit(
            run,
            launch,
            &mut grant,
            backend,
            account_lease,
            lane_launch,
        ))
        .await;
        self.preparing.lock().map_err(|_| persistence())?.remove(&run_id);
        let result = if grant.cancel.is_cancelled() {
            self.end_cancelled_preparation(run_id, result).await
        } else {
            result
        };
        if let Err(error) = &result {
            self.settle_dispatch_error(run_id, error).await?;
        }
        result
    }

    pub(super) async fn dispatch_with_permit(
        &self,
        run: AgentRun,
        launch: agents::GuestRunLaunch,
        grant: &mut RunGrant,
        backend: (Arc<dyn AgentRunner>, Arc<RunLifecycle>),
        account_lease: Option<AccountLeaseGuard>,
        lane_launch: Option<agents::PreparedLaneLaunch>,
    ) -> Result<AgentRun> {
        let (runner, lifecycle) = backend;
        let run_id = run.run_id;
        let permit = Arc::clone(&grant.permit);
        let repository_path = grant.repository_path.clone();
        let subscription_cli = lane_launch.is_some();
        let model_host = lane_launch
            .as_ref()
            .and_then(agents::PreparedLaneLaunch::model_host)
            .map(str::to_owned);

        let account_disk = lane_launch
            .as_ref()
            .and_then(|launch| launch.account_disks.as_ref())
            .and_then(|disks| Arc::clone(&disks.lease).downcast::<AccountDisk>().ok());
        let signed_in_inside = account_disk.is_some();

        let record = self.store.get_agent_run(run_id).await?;
        let account_package = self.account_package(&record)?;
        let capacity = self.dispatch_capacity()?;

        let bus = if is_automatic_review(&record.task_ref)? { None } else { self.bus.as_ref() };
        let may_idle = bus.is_some();
        self.unload_stored_outputs().await?;
        let observed_mailboxes = if let Some(bus) = bus {
            bus.run_mailbox_revisions(&BusPrincipalId(run_id.to_hex())).await?
        } else {
            Vec::new()
        };
        let prepared = match Box::pin(lifecycle.prepare(
            run_id,
            run.revision,
            permit.as_ref(),
            now_ms()?.max(run.updated_at_ms),
            capacity,
        ))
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
        self.take_waiting(run_id)?;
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
                    let tool = Self::subscription_tool(account_lease.as_ref())?;
                    let model = prepared
                        .input
                        .as_ref()
                        .and_then(AgentRunInput::provider_model)
                        .cloned()
                        .ok_or_else(persistence)?;
                    Ok::<_, Error>((tool, model))
                });
                let inbox_task = if let (Some(bus), Some((mcp_grant, _))) = (bus, &host_mcp) {
                    let bus = bus.clone();
                    let inbox_handle = Arc::clone(&handle);
                    let inbox_mcp_host_exit = Arc::clone(&mcp_host_exit);
                    let fence_value = mcp_grant.fence();

                    Some(tokio::spawn(async move {
                        let result = async {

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
                let (host_failed, mut host_failure) = tokio::sync::oneshot::channel();
                if let (Some((mcp_grant, effective)), Some(host)) = (host_mcp, &self.mcp_host) {
                    let host = Arc::clone(host);
                    let waiting = Arc::clone(&self.waiting_tool_calls);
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
                                    waiting,
                                )
                                .await;
                            if let Err(error) = &result {
                                retain_mcp_transport_cause(&mcp_host_exit, error).await;
                            }
                            if !relay_closed(&mcp_host_exit) {
                                if let Err(error) = &result
                                    && let Error::AgentTooling { reason } = error.root_cause()
                                    && host_failed.send(tooling_run_failure(*reason)).is_err()
                                {
                                    eprintln!("agent MCP host stopped after the run ended");
                                }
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
                    opened_at: std::time::Instant::now(),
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
                    account_refusal: AsyncMutex::new(None),
                    sign_in_ended: AtomicBool::new(false),
                    notify: Notify::new(),
                    consumed: AtomicBool::new(false),
                    finished: AtomicBool::new(false),
                    pending_inbox_failure_stop: AtomicBool::new(false),
                    stop_output: AtomicBool::new(false),
                    stop_output_notify: Notify::new(),
                });
                self.outputs.lock().await.insert(run_id, Arc::clone(&slot));
                let live_log = match self.live_logs.open(run_id, running.run.attempt) {
                    Ok(log) => Some(log),
                    Err(error) => {
                        eprintln!("agent run live log unavailable: {error}");
                        None
                    }
                };
                let file_tools = guest_file_tools(running.run.kind, running.run.required_isolation);
                let isolation = running.run.required_isolation;
                let output_handle = Arc::clone(&handle);
                let terminal_slot = Arc::clone(&slot);
                let artifact_store = Arc::clone(&self.store);
                let diagnostic_signal = Arc::clone(&mcp_host_exit);

                tokio::spawn(async move {
                    let result = async {
                        let mut stream = output_handle.take_output().await?;
                        validate_runner_output_until_stop(
                            run_id,
                            &mut stream,
                            subscription_cli,
                            subscription_cli,
                            slot.artifact_root.as_ref().map(|_| Arc::clone(&artifact_store)),
                            OutputStopSignals {
                                stop: Some((&slot.stop_output, &slot.stop_output_notify)),
                                await_on_interruption: true,
                                pending_inbox_failure: Some(&slot.pending_inbox_failure_stop),
                                handle: Some(&output_handle),
                            },
                            OutputCapture {
                                stderr_tail: Some(slot.stderr_tail.as_ref()),
                                diagnostic_signal: Some(&diagnostic_signal),
                                live_log: live_log.as_deref(),
                                account_refusal: model_host
                                    .as_deref()
                                    .map(|host| (host, &slot.account_refusal)),
                                file_tools,
                                isolation,
                            },
                        )
                        .await
                    }
                    .await;
                    if let Some(log) = &live_log
                        && let Err(error) = log.finish()
                    {
                        eprintln!("agent run live log incomplete: {error}");
                    }
                    if let Ok((Ok(output), _, _, _)) = &result
                        && let Some(diagnostic) = last_turn_failed_message(output.text().as_str())
                    {
                        *diagnostic_signal.diagnostic.lock().await = Some(diagnostic);
                    }
                    diagnostic_signal.diagnostic_ready.store(true, Ordering::Release);
                    diagnostic_signal.diagnostic_notify.notify_waiters();

                    let terminal_limit = matches!(&result, Ok((_, _, Some(_), _)));
                    let (output, raw_cli_output) = match result {
                        Ok((output, observed, terminal, raw_cli_output)) => {
                            if model_host.is_some()
                                && let Some(bytes) = raw_cli_output.as_deref()
                                && let Some(refusal) =
                                    agents::account_refusal_from_cli_output(bytes)
                            {
                                *slot.account_refusal.lock().await = Some(refusal);
                            }
                            if signed_in_inside
                                && raw_cli_output
                                    .as_deref()
                                    .is_some_and(agents::sign_in_ended_in_cli_output)
                            {
                                slot.sign_in_ended.store(true, Ordering::Release);
                            }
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
                                agents::limited_session_from_cli_output(
                                    tool, &model, file_tools, bytes,
                                )
                                .map(Some)
                            } else if output.terminal() == RunTerminal::Completed {
                                agents::completed_session_from_cli_output(
                                    tool, &model, file_tools, bytes,
                                )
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
                        repository_path,
                        account_lease,
                        account_package,
                        subscription_cli,
                        account_disk,
                    },
                );
                let live = Arc::clone(&self.live);
                let lifecycle = Arc::clone(&lifecycle);
                let store = Arc::clone(&self.store);
                let queue_notify = Arc::clone(&self.queue_notify);
                let services = self.clone();
                let terminal = handle.terminal_waiter();
                let ended_handle = Arc::clone(&handle);
                tokio::spawn(async move {
                    tokio::pin!(terminal);
                    let ended = async {
                        if let Some(mut inbox_task) = inbox_task {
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
                        }
                    };
                    let (mut terminal_result, task_result) = tokio::select! {
                        biased;
                        Ok(failure) = &mut host_failure => {
                            (Ok(()), Ok(InboxWorkerOutcome::Failed(failure)))
                        }
                        ended = ended => ended,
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
                    let (terminal_result, inbox_failure) = if ended_handle.ended_by_host() {
                        (ended_handle.terminal_waiter().await, None)
                    } else {
                        (terminal_result, inbox_failure)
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
                            services
                                .hand_off_unread_end(
                                    run_id,
                                    inbox_failure.is_none(),
                                    recovery_failure,
                                )
                                .await;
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
                            services
                                .hand_off_unread_end(
                                    run_id,
                                    inbox_failure.is_none(),
                                    recovery_failure,
                                )
                                .await;
                            return;
                        }
                    };
                    let limit_failure = if inbox_failure.is_none()
                        && terminal_signal.is_some()
                        && terminal_result.is_ok()
                    {
                        match entry.runner.inspect(entry.handle.as_ref()).await {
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
                            retire_admission_failure(
                                &services,
                                &mut entries,
                                &current,
                                recovery_failure,
                            )
                            .await;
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
                            retire_admission_failure(
                                &services,
                                &mut entries,
                                &current,
                                recovery_failure,
                            )
                            .await;
                            return;
                        };
                        let admission = match lease.limited(package, &signal) {
                            Ok(admission) => admission,
                            Err(Error::AgentRun { reason: AgentRunError::PoolCooling }) => {
                                PoolAdmission::Queued
                            }
                            Err(error) => {
                                eprintln!("model account limit settlement failed: {error}");
                                retire_admission_failure(
                                    &services,
                                    &mut entries,
                                    &current,
                                    recovery_failure,
                                )
                                .await;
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
                                retire_admission_failure(
                                    &services,
                                    &mut entries,
                                    &current,
                                    recovery_failure,
                                )
                                .await;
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
                        if !terminal_limit
                            && let Err(error) =
                                services.keep_waiting(run_id, Arc::clone(&entry.permit))
                        {
                            eprintln!("agent run retry lease not kept: {error}");
                        }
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
                    let repeated = if entry.subscription_cli
                        && terminal_confirmed
                        && matches!(inbox_failure, None | Some(RunFailure::AgentCliExited { .. }))
                    {
                        services.repeat_after_unread_model_list(&current, entry).await
                    } else {
                        Ok(false)
                    };
                    match repeated {
                        Ok(true) => {
                            if let Some(lease) = entry.account_lease.as_mut()
                                && let Err(error) = lease.release()
                            {
                                eprintln!("model account lease release failed: {error}");
                            }
                            services.outputs.lock().await.remove(&run_id);
                            entries.remove(&run_id);
                            queue_notify.notify_one();
                            return;
                        }
                        Ok(false) => {}
                        Err(error) => eprintln!("agent run could not start again: {error}"),
                    }
                    let idle_session = if entry.subscription_cli
                        && may_idle
                        && inbox_failure.is_none()
                        && terminal_result.is_ok()
                        && terminal_signal.is_none()
                    {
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
                                        services.keep_author_changes(&current, entry).await;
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
                                    let _ = cleaned;

                                    if settled.run.kind == RunKind::Author
                                        && let Err(error) =
                                            services.cleanup_abandoned_author(run_id).await
                                    {
                                        eprintln!("abandoned author cleanup failed: {error}");
                                    }
                                    entries.remove(&run_id);
                                    services.settlement_notify.notify_waiters();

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

                Ok(running.run)
            }
            Err(error) => {
                let machine_may_run = matches!(
                    &error,
                    Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } }
                ) || (stop_unproven(&error)
                    && self.store.get_agent_run(run_id).await?.run.state == RunState::Cancelling);
                if !machine_may_run {
                    self.store.release_agent_run_pending_output(run_id).await?;
                } else if let Some(mut lease) = account_lease {
                    lease.preserve_for_recovery()?;
                }
                let current = self.store.get_agent_run(run_id).await?;
                let transition = launch_error_transition(&error);
                if current.run.state == RunState::Preparing {
                    transition_record_async(self.store.as_ref(), &current, transition).await?;
                }
                Err(error)
            }
        }
    }

    pub(super) async fn guest_mcp_admission(
        &self,
        run: GuestMcpRun,
        repository_identity: &str,
        repository_path: &str,
        run_worktree_path: &Path,
        fence: u64,
        max_runtime: std::time::Duration,
    ) -> Result<Option<GuestMcpAdmission>> {
        let GuestMcpRun { run_id, run_kind } = run;
        let record = self.store.get_agent_run(run_id).await?;
        let automatic = is_automatic_review(&record.task_ref)?;
        if automatic && self.mcp_host.is_none() {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        let activations = if automatic {
            Vec::new()
        } else {
            list_server_activations(self.store.as_ref(), repository_identity)
                .await?
                .into_iter()
                .filter(|activation| activation.active())
                .collect::<Vec<_>>()
        };
        if activations.is_empty() && (self.mcp_host.is_none() || run_kind == RunKind::LocalTask) {
            return Ok(None);
        }
        let role = match run_kind {
            RunKind::LocalTask | RunKind::UserLayerBuild | RunKind::AccountSignIn => {
                return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
            }
            RunKind::Author => AgentRole::Author,
            RunKind::Reviewer => AgentRole::Reviewer,
            RunKind::Conflict => AgentRole::Conflict,
        };
        let branch_name = match current_worktree_branch(repository_path)? {
            WorktreeBranch::Named(name) => Some(name),
            WorktreeBranch::Detached => None,
        };
        let worktree_identity = repository_identity_from_directory(Path::new(repository_path))?;
        let effective = effective_configuration(
            self.store.as_ref(),
            self.scope.admit(Path::new(repository_path))?.common(),
            &ResolutionContext {
                branch_name,
                worktree_identity: Some(worktree_identity.as_str().to_owned()),
            },
        )
        .await?;
        validate_active_server_definitions(&effective, &activations, run_worktree_path)?;
        let configuration_digest = effective_configuration_digest(&effective)?;
        let mut approved_tools =
            match automatic_review_tools(self.store.as_ref(), &record, &effective)? {
                Some(tools) if !tools.contains(&GitVaneTool::CommitDiff) => {
                    return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
                }
                Some(tools) => tools,
                None => {
                    matching_tool_approvals(
                        self.store.as_ref(),
                        run_id,
                        repository_identity,
                        &configuration_digest,
                    )
                    .await?
                }
            };
        let template = RoleToolTemplate::new(role);
        approved_tools.retain(|tool| template.tools().contains(tool));
        if approved_tools.is_empty() && self.mcp_host.is_none() {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        let runtime_ms = i64::try_from(agents::longest_run(max_runtime).as_millis())
            .map_err(|_| Error::invalid_agent_run(InvalidRequestSite::GuestMcpRuntimeOverflow))?;
        let expires_at_ms = now_ms()?.checked_add(runtime_ms).ok_or_else(|| {
            Error::invalid_agent_run(InvalidRequestSite::GuestMcpGrantExpiryOverflow)
        })?;
        let guest_grant =
            RunToolGrant::new(run_id, fence, configuration_digest, approved_tools, expires_at_ms)
                .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })?;
        let grant = if automatic {
            guest_grant.clone()
        } else {
            host_grant(&guest_grant, role, &effective)?
        };
        if let Some(host) = &self.mcp_host {
            host.register(grant.clone(), role, repository_identity.to_owned(), effective.clone())
                .await?;
        }
        Ok(Some(GuestMcpAdmission { effective, activations, grant, guest_grant }))
    }

    pub(super) async fn start_prepared(
        &self,
        lifecycle: Arc<RunLifecycle>,
        prepared: AgentRunRecord,
        grant: &mut RunGrant,
        launch: agents::GuestRunLaunch,
        account_lease: Option<agents::AccountLease>,
        lane_launch: Option<agents::PreparedLaneLaunch>,
    ) -> Result<(
        AgentRunRecord,
        RunHandle,
        Option<(RunToolGrant, EffectiveConfiguration)>,
        Arc<RepositoryLocalLeasePermit>,
    )> {
        let admission = Arc::clone(&grant.admission);
        let repository_path = grant.repository_path.clone();
        let owner = grant.owner.clone();
        let run_id = prepared.run.run_id;
        let egress_account_id = match account_lease.as_ref() {
            Some(lease) => {
                let pool = self.current_account_pool()?.ok_or_else(persistence)?;
                Some(pool.leased_account(lease)?.credential_id)
            }
            None => None,
        };
        continue_preparing(&grant.cancel)?;
        let needs_position = prepared.run.worktree_id.is_none();
        let prepared = if prepared.run.worktree_id.is_some() {
            prepared
        } else {
            Box::pin(lifecycle.create_worktree(
                run_id,
                prepared.run.revision,
                RepositoryLeaseScope { repository_path: &repository_path, permit: &grant.permit },
                WorktreeId::generate()?,
                now_ms()?.max(prepared.run.updated_at_ms),
            ))
            .await?
        };
        grant.coordination = None;
        Arc::get_mut(&mut grant.permit)
            .ok_or(Error::RepositoryLeaseStateUnavailable)?
            .release_checkout_coordination()
            .map_err(|error| map_lease_error(&admission, error))?;
        let identity = recorded_worktree_identity(&prepared)?;
        continue_preparing(&grant.cancel)?;
        if needs_position && prepared.run.kind == RunKind::Author {
            prepare_author_worktree(&repository_path, &identity, &prepared.task_ref)?;
        }
        if needs_position && prepared.run.kind == RunKind::Reviewer {
            prepare_reviewer_worktree(&repository_path, &identity, &prepared.task_ref)?;
        }
        let (_, inspected_directory) = inspect_agent_worktree_pinned(&repository_path, &identity)
            .map_err(|error| inspection_refusal(run_id, error))?;
        let directory = WorktreeDirectoryIdentity::from_open_directory(inspected_directory)
            .map_err(|error| unreadable_directory(&identity.canonical_path, error))?;
        let worktree_path = identity
            .canonical_path
            .to_str()
            .ok_or_else(|| run_error(AgentRunError::EnvironmentRepositoryUnavailable))?;
        let head = git_engine::resolve_head_commit(worktree_path)?;
        if prepared.resume_session_id.is_none() {
            self.require_fork_confirmation(
                prepared.run.required_isolation,
                admission.common(),
                worktree_path,
                head.as_deref(),
            )?;
        }
        let data_dir = self
            .history_root
            .clone()
            .ok_or(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })?;
        let automatic = is_automatic_review(&prepared.task_ref)?;
        let lane_launch = if automatic {
            let launch =
                lane_launch.ok_or(Error::AgentTooling { reason: AgentToolingRejection::Denied })?;
            Some(launch.restricted_to_reading(prepared.run.required_isolation)?)
        } else {
            match lane_launch {
                Some(launch)
                    if repository_servers::passed_to(
                        prepared.run.kind,
                        prepared.run.required_isolation,
                    ) && launch.relay.is_some() =>
                {
                    Some(repository_servers::added(
                        &self.store,
                        admission.common(),
                        Path::new(worktree_path),
                        launch,
                    )?)
                }
                other => other,
            }
        };
        let isolation = prepared.run.required_isolation;
        let lane_launch = match guest_file_tools(prepared.run.kind, isolation) {
            agents::CliFileTools::CheckoutEdits => {
                let launch = lane_launch
                    .ok_or_else(|| run_error(AgentRunError::AccountCredentialUnavailable))?;
                Some(launch.allowing_file_edits(isolation)?)
            }
            agents::CliFileTools::CheckoutReads => {
                lane_launch.map(|launch| launch.allowing_file_reads(isolation)).transpose()?
            }
            agents::CliFileTools::Denied => lane_launch,
        };
        let web = !automatic && show_provider_web_allowed(&self.store, admission.common())?;
        let lane_launch = match lane_launch {
            Some(launch) if web => Some(launch.allowing_provider_web()),
            other => other,
        };
        let plan = match head.as_deref().filter(|_| !automatic) {
            Some(head) => runtime_environment_plan(
                worktree_path,
                head,
                &prepared.run.repository_id,
                &data_dir,
            )?,
            None => None,
        };
        if let (Some(plan), Some(commit)) = (&plan, head.as_deref()) {
            require_setup_approval(
                &self.store,
                &prepared.run.repository_id,
                isolation,
                commit,
                plan,
            )?;
        }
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
                let approval_digest = environment_approval_digest(&plan)?;
                Ok(AgentEnvironmentRun {
                    approval_digest,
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
            Some(environment) => {
                let capacity =
                    crate::agent_run_microvm::configured_resource_limits()?.scratch_bytes();
                let key =
                    AgentEnvironmentRun::scratch_snapshot_key(&environment.snapshot_key, capacity);
                environment.cache.select_setup_snapshot(&key)?
            }
            None => None,
        };
        let common_directory = File::from(
            open(
                admission.common(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| unreadable_directory(admission.common(), error.into()))?,
        );
        if !admission.metadata().matches_common_directory(&common_directory)? {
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
        let worktree_handle =
            self.leases.register_worktree(authority).map_err(|error| match error {
                LeaseError::AuthorityRefused => {
                    run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
                }
                error => map_lease_error(&admission, error),
            })?;
        let guest_mcp = Box::pin(self.guest_mcp_admission(
            GuestMcpRun { run_id, run_kind: prepared.run.kind },
            repository_identity.as_str(),
            &repository_path,
            &identity.canonical_path,
            grant.permit.grant().record().fence().get(),
            launch.limits.max_runtime,
        ))
        .await?;
        let host_mcp = guest_mcp
            .as_ref()
            .map(|admission| (admission.grant.clone(), admission.effective.clone()));
        if self.resolve_isolation_choice(admission.common())? != prepared.run.required_isolation {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: prepared.run.required_isolation.to_string(),
                micro_vm_refusal: None,
            }));
        }
        continue_preparing(&grant.cancel)?;
        let context = RunContext {
            run_id,
            attempt: prepared.run.attempt,
            account_lease,
            egress_account_id,
            worktree: identity,
            required_isolation: prepared.run.required_isolation,
            lease_fence: grant.permit.grant().record().fence(),
            launch_fence: Arc::new(LocalRunStartFence {
                permit: Arc::clone(&grant.permit),
                admission: Arc::clone(&admission),
                cancel: grant.cancel.clone(),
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
            guest_mcp,
            environment,
            host_relay: lane_launch,
            restored_environment_key,
        };
        let (record, handle) = Box::pin(lifecycle.start(
            run_id,
            prepared.run.revision,
            &grant.permit,
            context,
            now_ms()?.max(prepared.run.updated_at_ms),
        ))
        .await?;
        Ok((record, handle, host_mcp, Arc::clone(&grant.permit)))
    }
}

impl RunServices {
    async fn end_cancelled_preparation(
        &self,
        run_id: AgentRunId,
        result: Result<AgentRun>,
    ) -> Result<AgentRun> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.state != RunState::Cancelling {
            return result;
        }
        let settled = if result.as_ref().is_err_and(stop_unproven) {
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed)
        } else {
            RunTransition::confirmed_cancellation(&current.run)
        };
        let ended = transition_record_async(self.store.as_ref(), &current, settled).await?;
        if ended.state == RunState::RecoveryBlocked {
            return Ok(ended);
        }
        self.store.release_agent_run_pending_output(run_id).await?;
        self.queue_notify.notify_one();
        let retained = self.retain_active_worktree(ended).await?;
        if retained.disposition != WorktreeDisposition::RetainedUnknown {
            return Ok(retained);
        }
        let record = self.store.get_agent_run(run_id).await?;
        match self.remove_run_worktree(&record, git_engine::remove_clean_agent_worktree).await {
            Ok(removed) => Ok(removed),
            Err(error) => {
                tracing::warn!(%error, "the worktree of a cancelled preparation stays");
                Ok(retained)
            }
        }
    }
}

fn stop_unproven(error: &Error) -> bool {
    matches!(
        error,
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } }
            | Error::MicroVmTeardown { .. }
            | Error::PrimaryCleanup { .. }
    )
}

fn unreadable_directory(path: &Path, error: std::io::Error) -> Error {
    Error::Repo {
        operation: OPEN_RUN_DIRECTORY_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}
