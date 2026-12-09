use super::*;

impl RunServices {
    pub async fn reconcile(&self) -> Result<agents::ReconcileReport> {
        Box::pin(self.reconcile_inner(ReconcileScope::All)).await
    }

    pub(super) async fn reconcile_inner(
        &self,
        scope: ReconcileScope,
    ) -> Result<agents::ReconcileReport> {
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

    pub(super) fn start_queue_worker(&self) {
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

    pub(super) async fn drain_queue(&self) -> Result<(bool, bool)> {
        let _dispatch = self.dispatch_lock.lock().await;
        if Arc::strong_count(&self.queue_lifetime) == 1 {
            return Ok((false, false));
        }
        Box::pin(self.drain_queue_locked(None)).await
    }

    pub(super) async fn drain_queue_locked(
        &self,
        submitted_run: Option<AgentRunId>,
    ) -> Result<(bool, bool)> {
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

    pub(super) async fn fail_queued(&self, run_id: AgentRunId, failure: RunFailure) -> Result<()> {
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

    pub(super) async fn fail_waiting(
        &self,
        record: &AgentRunRecord,
        failure: RunFailure,
    ) -> Result<()> {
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

    pub(super) async fn recover_orphan(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<AgentRunRecord>> {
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

    pub(super) fn advance_reconcile_fence(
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
}
