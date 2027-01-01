use super::*;

const INSPECT_RUN_FOLDER_STEP: &str = "inspect run folder";

impl RunServices {
    pub async fn reconcile(&self) -> Result<agents::ReconcileReport> {
        Box::pin(self.reconcile_inner(ReconcileScope::All)).await
    }

    pub async fn ensure_reconciled(&self) -> Result<()> {
        if !self.reconciled.load(Ordering::Acquire) {
            self.reconcile().await?;
        }
        Ok(())
    }

    pub(super) async fn reconcile_inner(
        &self,
        scope: ReconcileScope,
    ) -> Result<agents::ReconcileReport> {
        let _reconcile = self.reconcile_lock.lock().await;
        let recovery_pending = if scope == ReconcileScope::All {
            self.retry_unsettled_microvm_recoveries().await?
        } else {
            false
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
                let chosen = match scope {
                    ReconcileScope::Run(run_id) => run_id == record.run.run_id,
                    _ => self.permits_run(record.run.run_id)?,
                };
                if !chosen {
                    continue;
                }
                if !self.in_reconciliation_scope(&record) {
                    live_agents.insert(record.run.run_id);
                    continue;
                }
                if is_waiting(record.run.state) && self.waiting_elsewhere(&record)? {
                    live_agents.insert(record.run.run_id);
                    waiting = true;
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
                let lost_since = if !owner_live
                    && matches!(
                        record.run.state,
                        RunState::Preparing
                            | RunState::Running
                            | RunState::Pausing
                            | RunState::Cancelling
                            | RunState::RecoveryBlocked
                    ) {
                    Some(self.last_sign_of_life(&record).await?)
                } else {
                    None
                };
                let mut unavailable = self.record_refusal(&record);
                if owner_live {
                    live_agents.insert(record.run.run_id);
                }
                let lost_local_handle = scope == ReconcileScope::All
                    && self.reconciled.load(Ordering::Acquire)
                    && unavailable.is_none()
                    && owner_live
                    && matches!(
                        record.run.state,
                        RunState::Running | RunState::Pausing | RunState::Cancelling
                    )
                    && !self.live.lock().await.contains_key(&record.run.run_id);
                let mut recovery_refused = false;
                if unavailable.is_none()
                    && !owner_live
                    && matches!(record.run.state, RunState::Preparing | RunState::RecoveryBlocked)
                    && record.run.worktree_id.is_none()
                {
                    match self.recover_orphan(&record, lost_since).await {
                        Ok(Some(recovered)) => {
                            record = recovered;
                            report.settled =
                                report.settled.checked_add(1).ok_or_else(persistence)?;
                        }
                        Ok(None) => {}
                        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {
                            unavailable = Some(RunFailure::WorktreeChanged)
                        }
                        Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } }) => {
                            recovery_refused = true
                        }
                        Err(error @ Error::AgentRun { .. }) => return Err(error),
                        Err(error) => {
                            tracing::warn!(%error, "an agent worktree could not be recovered");
                            unavailable = Some(refusal_failure(&error));
                        }
                    }
                }
                let recovery_runner =
                    self.backend.borrow().runner_for(record.run.required_isolation);
                let stop = if unavailable.is_some()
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
                let transition = if owner_live && unavailable.is_some() {
                    None
                } else if let Some(failure) = unavailable.filter(|_| {
                    !(record.run.state == RunState::RecoveryBlocked
                        && record.run.failure.as_ref().is_some_and(is_inbox_recoverable_failure))
                }) {
                    match record.run.state {
                        RunState::RecoveryBlocked
                            if record.run.failure.as_ref() == Some(&failure) =>
                        {
                            None
                        }
                        RunState::RecoveryBlocked => Some(RunTransition::RecoveryBlocked(failure)),
                        RunState::Idle | RunState::Paused if record.owner_instance_id.is_some() => {
                            Some(RunTransition::RecoveryBlocked(failure))
                        }
                        RunState::Queued
                        | RunState::Idle
                        | RunState::Paused
                        | RunState::WaitingForAccount => Some(RunTransition::Failed(failure)),
                        _ => Some(RunTransition::RecoveryBlocked(failure)),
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
                            } else if let Some(failure) = record
                                .run
                                .failure
                                .as_ref()
                                .filter(|failure| is_inbox_recoverable_failure(failure))
                            {
                                RunTransition::Failed(failure.clone())
                            } else if stop.is_some_and(RunnerStopProof::ended_leftovers) {
                                RunTransition::Failed(RunFailure::AppClosedLeftoversEnded)
                            } else if record.run.state == RunState::RecoveryBlocked {
                                RunTransition::Failed(RunFailure::RunnerLost)
                            } else {
                                RunTransition::Failed(RunFailure::AppClosed)
                            })
                        }
                        RunState::RecoveryBlocked
                            if record.run.failure == Some(RunFailure::StopUnconfirmed) =>
                        {
                            None
                        }
                        RunState::RecoveryBlocked
                            if record
                                .run
                                .failure
                                .as_ref()
                                .is_some_and(is_inbox_recoverable_failure) =>
                        {
                            None
                        }
                        _ => Some(RunTransition::unconfirmed_stop(&record.run)),
                    }
                };
                let mut settled = match transition {
                    Some(transition) => {
                        let next = match lost_since {
                            Some(at_ms) => {
                                self.terminal_transition_at(&record, transition, at_ms).await?
                            }
                            None => self.terminal_transition(&record, transition).await?,
                        };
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
                    discard_guest_leftovers(&current);
                    report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                }
                if matches!(settled.state, RunState::Failed | RunState::Cancelled)
                    && settled.disposition == WorktreeDisposition::RetainedUnknown
                {
                    settled = self.remove_ended_review_worktree(settled).await?;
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

                        if queued
                            || waiting
                            || report.blocked > 0
                            || recovery_pending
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
        if Arc::strong_count(&self.queue_lifetime) == 1 || self.finishing.load(Ordering::Acquire) {
            return Ok((false, false));
        }
        Box::pin(self.drain_queue_locked(None)).await
    }

    pub(super) async fn drain_queue_locked(
        &self,
        submitted_run: Option<AgentRunId>,
    ) -> Result<(bool, bool)> {
        self.release_settled_waiting().await?;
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
                if record.run.state == RunState::WaitingForAccount
                    && !self.claim_waiting(&record).await?
                {
                    continue;
                }
                if record.run.state == RunState::RecoveryBlocked {
                    blocked = true;
                } else if submitted_run.is_none() && record.run.state == RunState::WaitingForAccount
                {
                    let now = now_ms()?;
                    if let Some(failure) = self.record_refusal(&record) {
                        self.fail_waiting(&record, failure).await?;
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
                            Err(error) => {
                                let failure = match queued_failure(&error) {
                                    Some(failure) => failure,
                                    None => RunFailure::Admission,
                                };
                                self.fail_waiting(&record, failure).await?;
                            }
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
        if !queued.is_empty() {
            self.retry_freed_sign_ins().await;
        }
        let mut in_flight_admissions = HashSet::new();
        for record in queued {
            if !self.permits_run(record.run.run_id)? || !self.in_reconciliation_scope(&record) {
                continue;
            }
            if !self.claim_waiting(&record).await? {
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
            match self.resolve_isolation_choice(Path::new(&record.run.repository_id)) {
                Ok(class) if class == record.run.required_isolation => {}
                Ok(_) => {
                    self.fail_queued(record.run.run_id, RunFailure::IsolationUnavailable).await?;
                    continue;
                }
                Err(Error::AgentRun { reason: AgentRunError::ChoiceRequired { .. } }) => {
                    pending = true;
                    continue;
                }
                Err(Error::AgentRun { reason: AgentRunError::RunsNotAllowed { .. } }) => {
                    self.fail_queued(record.run.run_id, RunFailure::IsolationUnavailable).await?;
                    continue;
                }
                Err(error) => {
                    self.settle_queued(record.run.run_id, submitted_run, error).await?;
                    continue;
                }
            }
            let Some(status_path) = record.source_worktree_path.as_deref() else {
                self.fail_queued(record.run.run_id, RunFailure::SourceUnavailable).await?;
                continue;
            };
            match self.admit_queued_commit(&record, status_path) {
                Ok(()) => {}
                Err(Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { .. } }) => {
                    pending = true;
                    continue;
                }
                Err(error) => {
                    self.settle_queued(record.run.run_id, submitted_run, error).await?;
                    continue;
                }
            }
            if self.select_runner(record.run.required_isolation).is_err() {
                self.fail_queued(record.run.run_id, RunFailure::IsolationUnavailable).await?;
                continue;
            }
            let cli = match self.cli_for_run(record.run.kind, record.input.as_ref()) {
                Ok(cli) => cli,
                Err(error) => {
                    self.settle_queued(record.run.run_id, submitted_run, error).await?;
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
                    self.settle_queued(record.run.run_id, submitted_run, error).await?;
                    continue;
                }
            };
            let run_id = record.run.run_id;
            let dispatched =
                Box::pin(self.try_dispatch_locked(record.run, launch, &in_flight_admissions)).await;
            let mut held_too_long = false;
            let in_flight_here = self.live.lock().await.contains_key(&run_id);
            if !in_flight_here && let Err(error) = self.hold_waiting(run_id).await {
                tracing::warn!(%error, "a waiting agent run lost its claim");
            }
            match &dispatched {
                Err(Error::StoreHeldByOtherVersion { holders }) => {
                    held_too_long = self.dispatch_backoff.lock().await.record_held(
                        run_id,
                        tokio::time::Instant::now(),
                        holders,
                    );
                }
                Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } })
                    if in_flight_here => {}
                Err(Error::AgentRun { reason: AgentRunError::VmSignInsInUse { .. } }) => {
                    let mut backoff = self.dispatch_backoff.lock().await;
                    backoff.set_sign_in_wait(run_id, true);
                    backoff.record_conflict(run_id, tokio::time::Instant::now());
                }
                Err(
                    Error::RepositoryLeaseBusy { .. }
                    | Error::RepositoryScopeBusy
                    | Error::AgentRun {
                        reason: AgentRunError::Capacity | AgentRunError::LeaseOccupied { .. },
                    },
                ) => {
                    self.dispatch_backoff
                        .lock()
                        .await
                        .record_conflict(run_id, tokio::time::Instant::now());
                }
                outcome => {
                    let queued = matches!(outcome, Ok(run) if run.state == RunState::Queued);
                    let mut backoff = self.dispatch_backoff.lock().await;
                    if queued && backoff.waits_for_sign_in(run_id) {
                        backoff.record_conflict(run_id, tokio::time::Instant::now());
                    } else {
                        backoff.clear(run_id);
                    }
                }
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
                    Error::RepositoryLeaseBusy { .. }
                    | Error::RepositoryScopeBusy
                    | Error::AgentRun {
                        reason: AgentRunError::Capacity | AgentRunError::VmSignInsInUse { .. },
                    },
                ) => {
                    pending = true;
                    continue;
                }
                Err(error @ Error::StoreHeldByOtherVersion { .. }) => {
                    if !held_too_long {
                        pending = true;
                        continue;
                    }
                    let failure = RunFailure::Validation { reason: error.to_string() };
                    self.fail_queued(run_id, failure).await?;
                    if submitted_run == Some(run_id) {
                        return Err(error);
                    }
                }
                Err(
                    error @ Error::AgentRun {
                        reason:
                            AgentRunError::ChoiceRequired { .. }
                            | AgentRunError::ForkConfirmationRequired { .. },
                    },
                ) => {
                    self.settle_dispatch_error(run_id, &error).await?;
                    pending = true;
                }
                Err(error) => {
                    if let Some(failure) = queued_failure(&error) {
                        self.fail_queued(run_id, failure).await?;
                        if submitted_run == Some(run_id) {
                            return Err(error);
                        }
                        continue;
                    }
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

    pub(super) async fn retain_active_worktree(&self, run: AgentRun) -> Result<AgentRun> {
        if run.worktree_id.is_none() || run.disposition != WorktreeDisposition::Active {
            return Ok(run);
        }
        let current = self.store.get_agent_run(run.run_id).await?;
        let retained = transition_record_async(
            self.store.as_ref(),
            &current,
            RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
        )
        .await?;
        discard_guest_leftovers(&current);
        self.remove_ended_review_worktree(retained).await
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
            self.retain_active_worktree(failed).await?;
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
        self.retain_active_worktree(failed).await?;
        Ok(())
    }

    pub(super) async fn recover_orphan(
        &self,
        record: &AgentRunRecord,
        lost_since: Option<i64>,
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
            Err(error) => {
                return Err(agent_worktree_disk_error(
                    record.run.run_id,
                    INSPECT_RUN_FOLDER_STEP,
                    &path,
                    error,
                ));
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
                match lost_since {
                    Some(at_ms) => at_ms,
                    None => now_ms()?,
                }
                .max(record.run.updated_at_ms),
            )
            .await?;
        Ok(Some(recovered))
    }

    pub(super) fn advance_reconcile_fence(
        &self,
        record: &AgentRunRecord,
    ) -> Result<RepositoryLocalLeasePermit> {
        self.acquire_run_folder(record, &format!("{RUN_OWNER_PREFIX}{}", record.run.run_id))
    }

    pub(super) fn acquire_run_folder(
        &self,
        record: &AgentRunRecord,
        owner: &str,
    ) -> Result<RepositoryLocalLeasePermit> {
        let repository = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let repository_path = repository.to_str().ok_or_else(persistence)?;
        let worktree_path = agent_worktree_path(repository_path, record.run.run_id)?;
        let admission = Arc::new(self.scope.admit(&repository)?);
        LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases))
            .acquire_run_lease(admission, owner, &record.task_ref, &worktree_path)
            .map_err(map_lease_conflict)
    }
}

fn queued_failure(error: &Error) -> Option<RunFailure> {
    Some(match error {
        Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } } => {
            RunFailure::IsolationUnavailable
        }
        Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }
        | Error::WorkingFile { .. } => refusal_failure(error),
        Error::AgentRun { reason: AgentRunError::ModelRequired } => RunFailure::ModelRequired,
        Error::AgentRun { reason: AgentRunError::InvalidRequest { site } } => {
            RunFailure::InvalidRequestAt(*site)
        }
        Error::AgentRun { reason: AgentRunError::InputUnavailable { .. } } => {
            RunFailure::InvalidRequestAt(InvalidRequestSite::RunInputUnavailable)
        }
        Error::AgentRun { reason: AgentRunError::OutputUnread { .. } } => RunFailure::OutputUnread,
        Error::MicroVmRefused { reason: MicroVmRefusal::GuestTaskInputTooLarge { .. }, .. } => {
            RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge)
        }
        Error::AgentRun { reason: AgentRunError::VmSignInRequired { .. } } => {
            RunFailure::SubscriptionRefreshFailed
        }
        Error::AgentRun { reason: AgentRunError::AntigravityTermsUnconfirmed }
        | Error::MicroVmRefused {
            reason:
                MicroVmRefusal::ProgramMissing { .. } | MicroVmRefusal::ProgramDownloadFailed { .. },
            ..
        } => RunFailure::Validation { reason: error.to_string() },
        _ => RunFailure::Validation { reason: error.validation_reason()?.to_owned() },
    })
}

fn discard_guest_leftovers(record: &AgentRunRecord) {
    if record.run.worktree_id.is_none() {
        return;
    }
    let discarded = recorded_worktree_identity(record)
        .and_then(|identity| serde_json::to_string(&identity).map_err(|_| persistence()))
        .and_then(|identity| {
            engine_git::recover_agent_worktree_microvm_gitdir(&identity, record.run.run_id, false)
        });
    if let Err(error) = discarded {
        tracing::warn!(%error, "guest files of an ended run stay in its worktree");
    }
}
