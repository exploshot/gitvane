use super::*;
use crate::agent_run_remote::RunInstruction;
use crate::automatic_review::is_automatic_review;
use shared_errors::CompanionRejection;
use shared_types::companion::without_phone_origin;

const MAX_PHONE_FINGERPRINT_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BusAccess {
    Read,
    Write,
}

impl RunServices {
    pub async fn has_running_work(&self, finishing: bool) -> Result<bool> {
        self.finishing.fetch_or(finishing, Ordering::AcqRel);
        let Ok(_dispatch) = self.dispatch_lock.try_lock() else {
            return Ok(true);
        };
        if !self.live.lock().await.is_empty() {
            return Ok(true);
        }
        if finishing {
            return Ok(false);
        }
        Self::any_waiting_run(&self.store, |record| self.in_reconciliation_scope(record)).await
    }

    pub async fn any_waiting_run(
        store: &SqlStore,
        counts: impl Fn(&AgentRunRecord) -> bool + Send,
    ) -> Result<bool> {
        let mut cursor = None;
        loop {
            let page = store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
            if page.rows.iter().any(|record| is_waiting(record.run.state) && counts(record)) {
                return Ok(true);
            }
            if page.next_cursor.is_none() {
                return Ok(false);
            }
            cursor = page.next_cursor;
        }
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
        .with_origin(
            record.run.display_name,
            without_phone_origin(record.run.provider),
            record.run.ticket_ref,
        )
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

    pub(super) fn idle_flow_candidate(&self, record: &AgentRunRecord) -> Result<bool> {
        Ok(record.run.kind == RunKind::LocalTask
            && record.run.state == RunState::Idle
            && record.owner_instance_id.is_none()
            && self.permits_run(record.run.run_id)?
            && self.in_reconciliation_scope(record))
    }

    pub(super) async fn reconcile_idle_flow_run(&self, record: AgentRunRecord) -> Result<AgentRun> {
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

    pub(super) async fn settle_idle_flow_run(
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
            let (occupied, conflict) =
                active_run_counts(self.store.as_ref(), &detail.run, &HashSet::new()).await?;
            detail.repository_conflict_run_id = conflict;
            detail.queue_wait = self.queue_wait(run_id, occupied, conflict.is_some()).await?;
        }
        Ok(detail)
    }

    async fn queue_wait(
        &self,
        run_id: AgentRunId,
        occupied: usize,
        repository_busy: bool,
    ) -> Result<Option<AgentRunQueueWait>> {
        if repository_busy {
            return Ok(Some(AgentRunQueueWait::RepositoryBusy));
        }
        if occupied >= self.dispatch_capacity()? {
            return Ok(Some(AgentRunQueueWait::Capacity));
        }
        if self.dispatch_backoff.lock().await.waits_for_sign_in(run_id) {
            return Ok(Some(AgentRunQueueWait::SignInsInUse));
        }
        let record = self.store.get_agent_run(run_id).await?;
        let Some(source) = record.source_worktree_path.as_deref() else {
            return Ok(None);
        };
        match self.admit_queued_commit(&record, source) {
            Ok(()) => Ok(None),
            Err(Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { .. } }) => {
                Ok(Some(AgentRunQueueWait::ForkConfirmation))
            }
            Err(error) => {
                tracing::warn!(%error, "why a queued agent run waits could not be read");
                Ok(None)
            }
        }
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
        self.remove_run_worktree(&record, engine_git::remove_clean_agent_worktree).await
    }

    pub(super) async fn remove_ended_review_worktree(&self, run: AgentRun) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run.run_id).await?;
        if record.run.disposition != WorktreeDisposition::RetainedUnknown
            || !is_automatic_review(&record.task_ref)?
        {
            return Ok(run);
        }
        match self.remove_run_worktree(&record, engine_git::remove_clean_agent_worktree).await {
            Ok(removed) => Ok(removed),
            Err(error) => {
                tracing::warn!(%error, "the worktree of an ended automatic review stays");
                Ok(run)
            }
        }
    }

    pub(crate) async fn remove_run_worktree(
        &self,
        record: &AgentRunRecord,
        remove: fn(&str, &AgentWorktreeIdentity) -> Result<()>,
    ) -> Result<AgentRun> {
        let admission = self.admit_source(record)?;
        let identity = recorded_worktree_identity(record)?;
        let source = admission
            .canonical()
            .to_str()
            .ok_or_else(|| Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
        remove(source, &identity)?;
        let (next, step) = apply_run_transition(
            record,
            &RunTransition::Cleanup(WorktreeDisposition::Removed),
            now_ms()?.max(record.run.updated_at_ms),
        )?;
        self.store.transition_agent_run(record.run.run_id, record.run.revision, next, step).await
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

    pub(super) async fn cleanup_abandoned_author(&self, run_id: AgentRunId) -> Result<()> {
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

    pub(super) async fn bus_admission(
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

    pub(super) fn validate_bus_worktree(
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
            .map_err(|error| inspection_refusal(run_id, error))?;
        Ok(())
    }

    async fn in_bus_worktree<T, F>(
        &self,
        run_id: AgentRunId,
        access: BusAccess,
        operation: impl FnOnce() -> F + Send + 'static,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T>>,
    {
        let (admission, record) = self.bus_admission(run_id).await?;
        let stored_only = access == BusAccess::Read && super::kept::ended(record.run.state);
        let scope = Arc::clone(&self.scope);
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        tokio::task::spawn_blocking(move || {
            scope.with_valid_admission(&admission, || {
                if !stored_only {
                    Self::validate_bus_worktree(&admission, &record)?;
                }
                runtime.block_on(operation())
            })
        })
        .await
        .map_err(|_| persistence())?
    }

    pub async fn get_run_bus_mailboxes(
        &self,
        bus: BusService,
        run_id: AgentRunId,
    ) -> Result<Vec<BusMailbox>> {
        self.in_bus_worktree(run_id, BusAccess::Read, move || async move {
            bus.run_mailboxes(run_id).await
        })
        .await
    }

    pub async fn instruct(
        &self,
        bus: BusService,
        instruction: RunInstruction,
        admitted: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let RunInstruction { run_id, phone, body, idempotency_key } = instruction;
        if phone.is_empty()
            || phone.len() > MAX_PHONE_FINGERPRINT_BYTES
            || !phone.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(Error::Companion { reason: CompanionRejection::MalformedRequest });
        }
        bus.register_gui_human().await?;
        let listening = bus.clone();
        let recipients = self
            .in_bus_worktree(run_id, BusAccess::Write, move || async move {
                listening.run_mailboxes(run_id).await
            })
            .await?
            .into_iter()
            .map(|mailbox| mailbox.principal_id)
            .collect::<Vec<_>>();
        if recipients.is_empty() {
            return Err(Error::Companion { reason: CompanionRejection::RunNotListening });
        }
        admitted()?;
        bus.steer_run(run_id, Some(&phone), recipients, body, idempotency_key).await
    }

    pub async fn set_run_bus_mailbox_mode(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
    ) -> Result<()> {
        self.in_bus_worktree(run_id, BusAccess::Write, move || async move {
            bus.set_run_mailbox_mode(run_id, principal, mode).await
        })
        .await
    }

    pub async fn held_run_bus_page(
        &self,
        bus: &BusService,
        run_id: AgentRunId,
        request: BusPageRequest,
    ) -> Result<BusPage> {
        let bus = bus.clone();
        self.in_bus_worktree(run_id, BusAccess::Read, move || async move {
            bus.held_run_page(run_id, request).await
        })
        .await
    }

    pub async fn release_held_run_bus_delivery(
        &self,
        bus: BusService,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> Result<bool> {
        self.in_bus_worktree(run_id, BusAccess::Write, move || async move {
            bus.release_held_run_delivery(run_id, principal, delivery_id).await
        })
        .await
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
        tokio::task::spawn_blocking(move || author_artifact(&repository_path, &record))
            .await
            .map_err(|_| persistence())?
    }

    pub async fn publish_author(
        &self,
        admission: Arc<RepositoryAdmission>,
        run_id: AgentRunId,
        replace: bool,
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
                    engine_git::GitEnvironmentPolicy::ScrubInherited,
                    replace,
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

    pub(super) async fn unload_stored_outputs(&self) -> Result<()> {
        let mut slots: Vec<(AgentRunId, Arc<OutputSlot>, bool)> = self
            .outputs
            .lock()
            .await
            .iter()
            .map(|(run_id, slot)| (*run_id, Arc::clone(slot), false))
            .collect();
        slots.extend(self.retained_outputs.lock().await.iter().flat_map(|(run_id, retained)| {
            retained.iter().map(|slot| (*run_id, Arc::clone(slot), true))
        }));
        let mut excess = slots.len().saturating_sub(MAX_RETAINED_RUN_OUTPUTS);
        slots.sort_by_key(|(_, slot, _)| slot.opened_at);
        for (run_id, slot, earlier_attempt) in slots {
            if excess == 0 {
                break;
            }
            if !self.output_is_stored(run_id, &slot, earlier_attempt).await? {
                continue;
            }
            if earlier_attempt {
                let mut outputs = self.retained_outputs.lock().await;
                if let Some(retained) = outputs.get_mut(&run_id) {
                    retained.retain(|kept| !Arc::ptr_eq(kept, &slot));
                    if retained.is_empty() {
                        outputs.remove(&run_id);
                    }
                }
            } else {
                self.outputs.lock().await.remove(&run_id);
            }
            excess -= 1;
        }
        Ok(())
    }

    async fn output_is_stored(
        &self,
        run_id: AgentRunId,
        slot: &OutputSlot,
        earlier_attempt: bool,
    ) -> Result<bool> {
        if !slot.finished.load(Ordering::Acquire)
            || slot.artifact_root.is_none()
            || slot.artifact_capacity.load(Ordering::Acquire)
        {
            return Ok(false);
        }
        let recorded = slot.artifact_id.lock().await.is_some();
        if earlier_attempt {
            return Ok(recorded);
        }
        let state = match self.store.get_agent_run(run_id).await {
            Ok(record) => record.run.state,
            Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => return Ok(true),
            Err(error) => return Err(error),
        };
        Ok(match state {
            RunState::Idle | RunState::Completed | RunState::Cancelled => recorded,
            RunState::Failed => true,
            _ => false,
        })
    }

    pub(super) async fn read_retained_output_or_reference(
        &self,
        run_id: AgentRunId,
    ) -> Result<AgentRunOutput> {
        let _dispatch = self.dispatch_lock.lock().await;
        let run = self.store.get_agent_run(run_id).await?.run;
        if !matches!(
            run.state,
            RunState::Idle
                | RunState::Completed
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
            RunState::Idle | RunState::Completed => RunTerminal::Completed,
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
        self.get(run_id).await?;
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
        self.list_since(repository_path, None, cursor, limit).await
    }

    pub async fn list_since(
        &self,
        repository_path: String,
        created_since_ms: Option<i64>,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        let repository_id = self.admit_path(&repository_path)?;
        let (rows, next) = self
            .store
            .list_agent_runs_since(repository_id, created_since_ms, cursor, limit)
            .await?
            .into_parts();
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
        let repository_id = self.admit_path(&repository_path)?;
        if run_ids.len() > MAX_PAGE_ROWS {
            return Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest });
        }
        self.store.list_agent_run_metrics(repository_id, run_ids).await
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
                    let inspection = match record.worktree_admin_identity.as_ref() {
                        Some(admin_identity) => inspect_agent_worktree(
                            &repository_path,
                            &AgentWorktreeIdentity {
                                repository_id: repository_id.clone(),
                                worktree_id,
                                canonical_path: PathBuf::from(&worktree.path),
                                admin_identity: admin_identity.clone(),
                            },
                        ),
                        None => Err(persistence()),
                    };
                    match inspection {
                        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {}
                        inspected => {
                            if owner.is_some() {
                                return Err(persistence());
                            }
                            if let Err(error) = inspected {
                                tracing::warn!(%error, "kept agent worktree could not be read");
                                availability = AgentWorktreeAvailability::Unavailable;
                            }
                            owner = Some(AgentWorktreeOwner {
                                repository_id: repository_id.clone(),
                                worktree_id,
                                worktree_path: worktree.path.clone(),
                                run_id: record.run.run_id,
                                state: record.run.state,
                            });
                        }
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

    pub(super) async fn release_orphaned_terminal_output(&self, run_id: AgentRunId) -> Result<()> {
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

    pub(super) async fn release_orphaned_terminal_outputs(&self) -> Result<()> {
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

    pub async fn finish(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        Box::pin(self.control(run_id, revision, Control::Finish)).await
    }

    pub async fn pause(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        Box::pin(self.control(run_id, revision, Control::Pause)).await
    }

    pub async fn resume(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let _dispatch = self.dispatch_lock.lock().await;
        self.requeue_resumed(run_id, revision).await?;
        Box::pin(self.drain_queue_locked(Some(run_id))).await?;
        Ok(self.store.get_agent_run(run_id).await?.run)
    }

    pub async fn resume_external_admitted(
        &self,
        run_id: AgentRunId,
        revision: u64,
    ) -> Result<AgentRun> {
        let queued = self.requeue_resumed(run_id, revision).await?;
        self.spawn_submitted_dispatch(run_id, None);
        Ok(queued)
    }

    async fn requeue_resumed(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.scope.require_granted_common_directory(Path::new(&record.run.repository_id))?;
        self.refuse_while_taken_over(&record)?;
        if record.input.is_none() {
            return Err(run_error(AgentRunError::InputUnavailable { run_id: run_id.to_hex() }));
        }
        let resolved_isolation =
            self.resolve_isolation_choice(Path::new(&record.run.repository_id))?;
        if resolved_isolation != record.run.required_isolation {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: record.run.required_isolation.to_string(),
                micro_vm_refusal: None,
            }));
        }
        self.select_runner(record.run.required_isolation)?;
        self.admit_record(&record)?;
        if record.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if !matches!(record.run.state, RunState::Paused | RunState::Idle) {
            return Err(invalid_transition(record.run.state, RunState::Queued));
        }
        let cli = self.cli_for_run(record.run.kind, record.input.as_ref())?;
        self.resolve_run_launch(record.run.required_isolation, cli)?;
        let unread = self.store.agent_run_has_unread_output(run_id).await?;
        let retain_unread = record.run.state == RunState::Idle && unread;
        if unread && !retain_unread {
            return Err(run_error(AgentRunError::OutputUnread { run_id: run_id.to_hex() }));
        }
        self.account_package(&record)?;
        if let Some(refusal) = self.worktree_refusal(&record) {
            return Err(refusal);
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
        if record.run.state == RunState::Idle
            && let Some(delivery_id) =
                self.store.pending_agent_run_inbox_wake(run_id, revision).await?
        {
            self.store.record_agent_run_inbox_wake(run_id, delivery_id, revision).await?;
        }
        let (queued, step) =
            apply_run_transition(&record, &RunTransition::ResumeQueued, resume_at_ms)?;
        let resumed = queued.run.clone();
        let mut outputs = self.outputs.lock().await;
        self.store
            .transition_agent_run_requeueing_output(run_id, revision, queued, step, retain_unread)
            .await?;
        let previous = if retain_unread { outputs.remove(&run_id) } else { None };
        self.paused_proofs.lock().await.remove(&run_id);
        drop(outputs);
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
        self.start_queue_worker();
        self.hold_waiting(run_id).await?;
        self.queue_notify.notify_one();
        Ok(resumed)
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
}
