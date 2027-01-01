use super::*;

const OUTPUT_TIME_OPERATION: &str = "read agent run output time";

impl RunServices {
    pub(super) async fn terminal_transition(
        &self,
        current: &AgentRunRecord,
        transition: RunTransition,
    ) -> Result<AgentRun> {
        self.terminal_transition_with_artifacts(current, transition, None).await
    }

    pub(super) async fn terminal_transition_at(
        &self,
        current: &AgentRunRecord,
        transition: RunTransition,
        at_ms: i64,
    ) -> Result<AgentRun> {
        let run = transition_record_at(self.store.as_ref(), current, transition, at_ms).await?;
        self.settlement_notify.notify_waiters();
        Ok(run)
    }

    pub(super) async fn last_sign_of_life(&self, record: &AgentRunRecord) -> Result<i64> {
        let detail = self
            .store
            .get_agent_run_detail(record.run.run_id, None, None, AGENT_RUN_PAGE_LIMIT)
            .await?;
        let written_at_ms = match self.store.get_microvm_record_for_run(record.run.run_id).await? {
            Some(session) => modified_ms(Path::new(&session.scratch_path))?,
            None => None,
        };
        let now = now_ms()?;
        Ok(detail
            .egress_allowed
            .iter()
            .map(|allowed| allowed.observed_at_ms)
            .chain(written_at_ms.map(|written| written.min(now)))
            .fold(record.run.updated_at_ms, i64::max))
    }

    pub(super) async fn terminal_transition_with_artifacts(
        &self,
        current: &AgentRunRecord,
        transition: RunTransition,
        artifacts: Option<(PathBuf, Vec<AgentArtifactWriteInput>)>,
    ) -> Result<AgentRun> {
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

        Ok(run)
    }

    pub(super) async fn terminal_failure_transition(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
        failure: RunFailure,
    ) -> Result<AgentRun> {
        let failure = sign_in_failure(entry, failure);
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

    pub(super) async fn retry_terminal_failure_transition(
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

    pub(super) async fn retry_terminal_transition(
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

    pub(super) async fn stop_terminal_guest(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
    ) -> Result<RunnerStopReport> {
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
        Ok(stop)
    }

    pub(super) async fn repeat_after_unread_model_list(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
    ) -> Result<bool> {
        let chosen = current
            .input
            .as_ref()
            .and_then(AgentRunInput::provider_model)
            .is_some_and(|model| model.as_str() != agents::ACCOUNT_DEFAULT_MODEL);
        let run_id = current.run.run_id;
        let attempt = current.run.attempt.value();
        let repeated = self.model_list_repeats.lock().await.get(&run_id).copied();
        if chosen || repeated.and_then(|from| from.checked_add(1)) == Some(attempt) {
            return Ok(false);
        }
        let slot = &entry.output_slot;
        tokio::time::timeout(INBOX_OUTPUT_SETTLEMENT_TIMEOUT, async {
            loop {
                let notified = slot.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if slot.finished.load(Ordering::Acquire) {
                    break;
                }
                notified.await;
            }
        })
        .await
        .map_err(|_| persistence())?;
        let Some(stdout) = slot.failure_output.lock().await.clone() else {
            return Ok(false);
        };
        if !agents::codex_model_list_unread(&stdout, &slot.stderr_tail.lock().await) {
            return Ok(false);
        }
        self.stop_terminal_guest(current, entry).await?;
        self.model_list_repeats.lock().await.insert(run_id, attempt);
        let session_id = current.resume_session_id.clone();
        self.retry_terminal_transition(current, RunTransition::RetryAfterLimit { session_id })
            .await?;
        eprintln!(
            "agent run {} starts again, Codex could not read its model list",
            current.run.run_id
        );
        Ok(true)
    }

    pub(super) async fn keep_author_changes(&self, current: &AgentRunRecord, entry: &LiveRun) {
        let repository = entry.repository_path.clone();
        let record = current.clone();
        let committed =
            tokio::task::spawn_blocking(move || commit_author_changes(&repository, &record))
                .await
                .map_err(|_| persistence())
                .and_then(|committed| committed);
        if let Err(error) = committed {
            eprintln!("agent run changes not committed: {error}");
        }
    }

    pub(super) async fn settle_terminal(
        &self,
        current: &AgentRunRecord,
        entry: &LiveRun,
        now: i64,
    ) -> Result<AgentRunRecord> {
        let stop = self.stop_terminal_guest(current, entry).await?;
        if let RunnerStopVerdict::Exited(
            evidence @ RunnerExitEvidence::MicroVm(GuestExit::ModelKeyRefused { .. }),
        ) = stop.verdict()
        {
            self.terminal_failure_transition(current, entry, evidence.run_failure()).await?;
            return self.store.get_agent_run(current.run.run_id).await;
        }
        let invalid_cause = {
            let output = entry.output_slot.value.lock().await;
            match output.as_ref() {
                Some(Err(Error::AgentRun {
                    reason: AgentRunError::OutputInvalid { cause, .. },
                })) => Some(cause.clone()),
                _ => None,
            }
        };
        if invalid_cause.is_none()
            && matches!(
                stop.verdict(),
                RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                    code
                })) if code != SUCCESS_GUEST_EXIT_CODE
            )
            && let Some(refusal) = *entry.output_slot.account_refusal.lock().await
        {
            self.terminal_failure_transition(
                current,
                entry,
                RunFailure::ModelAccountRefused { refusal },
            )
            .await?;
            return self.store.get_agent_run(current.run.run_id).await;
        }
        let artifacts = if invalid_cause.is_none()
            && matches!(
                stop.verdict(),
                RunnerStopVerdict::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code {
                    code: SUCCESS_GUEST_EXIT_CODE
                }))
            ) {
            self.keep_author_changes(current, entry).await;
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

    pub(super) async fn settle_output_invalid(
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

    pub(super) async fn fail_running_inbox_delivery(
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
                RunnerLiveness::Exited(
                    evidence @ RunnerExitEvidence::MicroVm(GuestExit::ModelKeyRefused { .. }),
                ) => evidence.run_failure(),
                _ => failure,
            }
        } else {
            failure
        };
        let failure = match *entry.output_slot.account_refusal.lock().await {
            Some(refusal)
                if matches!(
                    failure,
                    RunFailure::AgentCliExited { .. }
                        | RunFailure::InboxRelayExited { .. }
                        | RunFailure::InboxRelayUnavailable
                ) =>
            {
                RunFailure::ModelAccountRefused { refusal }
            }
            _ => failure,
        };
        self.retry_terminal_failure_transition(&intent, entry, failure).await?;
        self.store.get_agent_run(intent.run.run_id).await
    }

    pub(super) fn complete_account_lease(&self, lease: &mut AccountLeaseGuard) -> Result<()> {
        lease.complete()
    }

    pub(super) async fn reconcile_terminal_recovery(&self) -> Result<()> {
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
            if let Some(failure) =
                current.run.failure.as_ref().filter(|failure| is_inbox_recoverable_failure(failure))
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

                self.queue_notify.notify_one();
                continue;
            }
            if is_inbox_recoverable_failure(&failure) {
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

    pub(super) async fn log_inbox_recovery_error_once(&self, run_id: AgentRunId, error: &Error) {
        if self.terminal_recovery_errors.lock().await.insert(run_id) {
            eprintln!("agent inbox terminal recovery failed: {error}");
        }
    }

    pub(super) async fn hand_off_unread_end(
        &self,
        run_id: AgentRunId,
        settle_by_exit: bool,
        failure: RunFailure,
    ) {
        if settle_by_exit {
            self.pending_terminal_settlements.lock().await.insert(run_id);
        }
        self.hand_off_terminal_recovery(run_id, failure).await;
    }

    pub(super) async fn hand_off_terminal_recovery(&self, run_id: AgentRunId, failure: RunFailure) {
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

    pub(super) async fn retry_pending_recovery_proofs(&self) {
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

    pub(super) async fn log_recovery_completion_error_once(
        &self,
        run_id: AgentRunId,
        error: &Error,
    ) {
        if self.record_recovery_completion_error(run_id, error).await {
            eprintln!("agent run recovery completion unavailable: {error}");
        }
    }

    pub(super) async fn retry_unsettled_microvm_recoveries(&self) -> Result<bool> {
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
            ) || !attempted.insert(record.session.run_id)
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

    pub(super) async fn log_microvm_recovery_error_once(&self, run_id: AgentRunId, error: &Error) {
        if record_recovery_error_cause_once(&self.microvm_recovery_errors, run_id, error).await {
            eprintln!("agent run recovery proof unavailable: {error}");
        }
    }

    pub(super) fn spawn_idle_wake(&self, run_id: AgentRunId) {
        let Some(bus) = self.bus.clone() else {
            return;
        };
        let services = self.clone();
        tokio::spawn(async move {
            if !services.idle_wakes.lock().await.insert(run_id) {
                return;
            }
            let result = services.wait_for_idle_wake(&bus, run_id).await;
            services.idle_wakes.lock().await.remove(&run_id);
            if let Err(error) = result {
                eprintln!("agent inbox wake unavailable: {error}");
            }
        });
    }

    pub(super) async fn wait_for_idle_wake(
        &self,
        bus: &BusService,
        run_id: AgentRunId,
    ) -> Result<()> {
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
                    if run_paid_by_key(&self.store, &record).await? {
                        return Ok(());
                    }
                    if let Some(failure) = self.record_refusal(&record) {
                        match self
                            .terminal_transition(&record, RunTransition::Failed(failure))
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
                    self.store
                        .record_agent_run_inbox_wake(run_id, delivery_id, record.run.revision)
                        .await?;
                    match self.resume(run_id, record.run.revision).await {
                        Ok(_) => {
                            lease_conflicts = 0;
                            continue;
                        }
                        Err(Error::AgentRun { reason: AgentRunError::Capacity }) => {
                            lease_conflicts = 0;
                            tokio::select! {
                                () = self.queue_notify.notified() => {}
                                () = tokio::time::sleep(QUEUE_RETRY_INTERVAL) => {}
                            }
                            continue;
                        }
                        Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } }) => {
                            let delay = if lease_conflicts < INBOX_LEASE_FAST_RETRIES {
                                lease_conflicts += 1;
                                QUEUE_RETRY_INTERVAL
                            } else {
                                QUEUE_IDLE_INTERVAL
                            };
                            tokio::time::sleep(delay).await;
                            continue;
                        }
                        Err(
                            error @ (Error::AgentRun {
                                reason: AgentRunError::WorktreeChanged { .. },
                            }
                            | Error::WorkingFile { .. }),
                        ) => {
                            let current = self.store.get_agent_run(run_id).await?;
                            if current.run.state == RunState::Idle {
                                self.terminal_transition(
                                    &current,
                                    RunTransition::Failed(refusal_failure(&error)),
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
}

fn sign_in_failure(entry: &LiveRun, failure: RunFailure) -> RunFailure {
    let reported = matches!(
        failure,
        RunFailure::RunnerExitCode { .. }
            | RunFailure::RunnerFailed
            | RunFailure::AgentCliExited { .. }
            | RunFailure::InboxRelayExited { .. }
            | RunFailure::InboxRelayUnavailable
            | RunFailure::InboxDeliveryFailed
            | RunFailure::OutputInvalid { .. }
            | RunFailure::ModelUnavailable
    );
    match &entry.account_disk {
        Some(disk) if reported && entry.output_slot.sign_in_ended.load(Ordering::Acquire) => {
            if let Err(error) = disk.forget_sign_in() {
                eprintln!("ended agent sign-in stays recorded: {error}");
            }
            RunFailure::SubscriptionRefreshFailed
        }
        _ => failure,
    }
}

fn modified_ms(path: &Path) -> Result<Option<i64>> {
    let unreadable = |detail: String| Error::WorkingFile {
        operation: OUTPUT_TIME_OPERATION,
        path: path.display().to_string(),
        detail,
    };
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error.to_string())),
    };
    let since_epoch = metadata
        .modified()
        .map_err(|error| unreadable(error.to_string()))?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| unreadable(error.to_string()))?;
    i64::try_from(since_epoch.as_millis()).map(Some).map_err(|error| unreadable(error.to_string()))
}
