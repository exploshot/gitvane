use super::*;

const PREPARATION_CANCEL_ATTEMPTS: usize = 8;

impl RunServices {
    pub(crate) fn admit_path(&self, path: &str) -> Result<String> {
        validate_agent_run_repository_path(path)?;
        let admission = self.scope.admit(Path::new(path))?;
        repository_id(admission.common())
    }

    pub(super) fn admit_record(&self, record: &AgentRunRecord) -> Result<()> {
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

    pub(super) fn admit_source(&self, record: &AgentRunRecord) -> Result<RepositoryAdmission> {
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

    pub(super) fn worktree_refusal(&self, record: &AgentRunRecord) -> Option<Error> {
        let run_id = record.run.run_id;
        let changed = || run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() });
        let (Some(worktree_id), Some(path), Some(admin)) = (
            record.run.worktree_id,
            record.run.worktree_path.as_deref(),
            record.worktree_admin_identity.as_deref(),
        ) else {
            return record.run.worktree_id.map(|_| changed());
        };
        let worktree = Path::new(path);
        let Ok(repository_path) =
            self.scope.admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))
        else {
            return Some(changed());
        };
        let Some(repository_path) = repository_path.to_str() else {
            return Some(changed());
        };
        let identity = AgentWorktreeIdentity {
            repository_id: record.run.repository_id.clone(),
            worktree_id,
            canonical_path: worktree.to_path_buf(),
            admin_identity: admin.to_owned(),
        };
        inspect_agent_worktree(repository_path, &identity)
            .err()
            .map(|error| inspection_refusal(run_id, error))
    }

    pub(super) fn record_refusal(&self, record: &AgentRunRecord) -> Option<RunFailure> {
        match self.worktree_refusal(record) {
            Some(refusal) => Some(refusal_failure(&refusal)),
            None => self.admit_record(record).err().map(|_| RunFailure::WorktreeChanged),
        }
    }

    pub(super) fn owner_live(&self, record: &AgentRunRecord) -> Result<bool> {
        let (Some(lease_id), Some(fence), Some(owner)) =
            (record.lease_id.as_deref(), record.lease_fence, record.owner_instance_id.as_deref())
        else {
            return Ok(false);
        };
        Ok(self.run_folder_holder(record)?.is_some_and(|lease| {
            lease.holder().lease_id().to_hex() == lease_id
                && lease.fence().get() == fence
                && lease.holder().owner() == owner
                && lease.status() == RepositoryLeaseStatus::Active
        }))
    }

    pub(super) fn run_folder_holder(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<RepositoryLeaseControlRecord>> {
        let Some((admission, backend)) = self.run_folder_backend(record)? else { return Ok(None) };
        backend.live_record().map_err(|error| map_lease_error(&admission, error))
    }

    pub(super) fn last_run_folder_lease(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<RepositoryLeaseControlRecord>> {
        let Some((admission, backend)) = self.run_folder_backend(record)? else { return Ok(None) };
        backend.current_record().map_err(|error| map_lease_error(&admission, error))
    }

    fn run_folder_backend(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<(Arc<RepositoryAdmission>, RepositoryLocalLeaseBackend)>> {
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
            return Ok(None);
        }
        let repository_path = path.to_str().ok_or_else(persistence)?;
        let worktree_path = agent_worktree_path(repository_path, record.run.run_id)?;
        let backend = RepositoryLocalLeaseBackend::for_run_worktree(
            scope,
            Arc::clone(&admission),
            &worktree_path,
        )?;
        Ok(Some((admission, backend)))
    }

    pub async fn owner_lost(&self, run_id: AgentRunId) -> Result<bool> {
        Ok(self.lost_revision(run_id).await?.is_some())
    }

    async fn lost_revision(&self, run_id: AgentRunId) -> Result<Option<u64>> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        let lost = has_owner(record.run.state) && !self.owner_live(&record)?;
        Ok(lost.then_some(record.run.revision))
    }

    pub(crate) async fn settle_lost(&self, run_id: AgentRunId) -> Result<Option<AgentRun>> {
        let Some(revision) = self.lost_revision(run_id).await? else {
            return Ok(None);
        };
        if self.dispatch_lock.try_lock().is_err() {
            return Ok(None);
        }
        tokio::time::sleep(OWNER_LOSS_CONFIRMATION).await;
        let Ok(_dispatch) = self.dispatch_lock.try_lock() else {
            return Ok(None);
        };
        if self.lost_revision(run_id).await? != Some(revision)
            || self.live.lock().await.contains_key(&run_id)
        {
            return Ok(None);
        }
        match Box::pin(self.reconcile_inner(ReconcileScope::Run(run_id))).await {
            Ok(_) | Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {}
            Err(error) => return Err(error),
        }
        self.start_queue_worker();
        self.queue_notify.notify_one();
        let run = self.store.get_agent_run(run_id).await?.run;
        if matches!(run.state, RunState::Failed | RunState::Cancelled) {
            self.release_orphaned_terminal_output(run_id).await?;
            self.release_ended_account(run_id);
        }
        Ok(Some(run))
    }

    fn release_ended_account(&self, run_id: AgentRunId) {
        let cleanup = self.current_account_pool().and_then(|pool| match pool {
            Some(pool) => pool.cancel(run_id),
            None => Ok(()),
        });
        if let Err(error) = cleanup {
            eprintln!("agent run account cancellation failed: {error}");
        }
    }

    pub(super) fn owner_conflict(&self, record: &AgentRunRecord) -> Result<Error> {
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

    pub(super) async fn cancel_unowned(&self, original: &AgentRunRecord) -> Result<AgentRun> {
        let _reconcile = self.reconcile_lock.lock().await;
        let record = self.store.get_agent_run(original.run.run_id).await?;
        if record.run.revision != original.run.revision {
            return Err(run_error(AgentRunError::RevisionConflict {
                run_id: original.run.run_id.to_hex(),
            }));
        }
        self.admit_record(&record)?;
        if let Some(refusal) = self.worktree_refusal(&record) {
            return Err(refusal);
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
                    micro_vm_refusal: self.micro_vm_refusal(),
                })
            })?;
        let proof = runner
            .recover_lost(record.run.run_id, record.run.attempt, old_fence)
            .await
            .map_err(|error| match error {
                Error::Agent { .. } => {
                    tracing::warn!(%error, "a blocked run could not be proven stopped");
                    run_error(AgentRunError::StopUnconfirmed { run_id: record.run.run_id.to_hex() })
                }
                other => other,
            })?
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
        if record.run.state != RunState::Cancelling {
            self.terminal_transition(&record, RunTransition::CancelRequested).await?;
        }
        let current = self.store.get_agent_run(record.run.run_id).await?;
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
        cancelled = self.retain_active_worktree(cancelled).await?;
        self.release_ended_account(cancelled.run_id);
        self.queue_notify.notify_one();
        Ok(cancelled)
    }

    pub(super) async fn control(
        &self,
        run_id: AgentRunId,
        revision: u64,
        action: Control,
    ) -> Result<AgentRun> {
        if matches!(action, Control::Cancel)
            && let Some(run) = self.cancel_preparation(run_id).await?
        {
            return Ok(run);
        }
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
            return self.retain_active_worktree(cancelled).await;
        }
        if matches!(action, Control::Cancel)
            && record.run.state == RunState::WaitingForAccount
            && record.owner_instance_id.is_none()
            && self.record_refusal(&record).is_some()
        {
            transition_record_async(self.store.as_ref(), &record, RunTransition::CancelRequested)
                .await?;
            let intent = self.store.get_agent_run(run_id).await?;
            let cancelled =
                transition_record_async(self.store.as_ref(), &intent, RunTransition::Cancelled)
                    .await?;
            self.release_ended_account(run_id);
            self.queue_notify.notify_one();
            return self.retain_active_worktree(cancelled).await;
        }
        if !matches!(
            record.run.state,
            RunState::Idle | RunState::Paused | RunState::WaitingForAccount
        ) {
            let mut live = self.live.lock().await;
            let Some(entry) = live.get_mut(&run_id) else {
                drop(live);
                if matches!(action, Control::Cancel)
                    && (record.run.state == RunState::RecoveryBlocked
                        || (has_owner(record.run.state)
                            && !self.owner_live(&record)?
                            && self
                                .backend
                                .borrow()
                                .runner_for(record.run.required_isolation)
                                .is_some()))
                {
                    return self.cancel_unowned(&record).await;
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
                Control::Finish => {
                    return Err(invalid_transition(record.run.state, RunState::Completed));
                }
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
        if matches!(action, Control::Cancel)
            && record.run.state == RunState::WaitingForAccount
            && self.waiting_elsewhere(&record)?
        {
            let cancelled =
                transition_record_async(self.store.as_ref(), &record, RunTransition::Cancelled)
                    .await?;
            if let Some(pool) = self.current_account_pool()? {
                pool.cancel(run_id)?;
            }
            return Ok(cancelled);
        }
        self.take_waiting(run_id)?;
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
        if matches!(
            (action, record.run.state, controlled.state),
            (Control::Cancel, RunState::Idle | RunState::Paused, RunState::Cancelled)
                | (Control::Finish, RunState::Idle, RunState::Completed)
        ) {
            let cleaned = self.cleanup_paused_cancel(&record).await?;
            self.queue_notify.notify_one();
            return Ok(cleaned);
        }
        if matches!(action, Control::Cancel) {
            self.queue_notify.notify_one();
        }
        Ok(controlled)
    }

    async fn cancel_preparation(&self, run_id: AgentRunId) -> Result<Option<AgentRun>> {
        let cancel = self.preparing.lock().map_err(|_| persistence())?.get(&run_id).cloned();
        let Some(cancel) = cancel else { return Ok(None) };
        for _ in 0..PREPARATION_CANCEL_ATTEMPTS {
            let record = self.store.get_agent_run(run_id).await?;
            if !matches!(record.run.state, RunState::Queued | RunState::Preparing) {
                return Ok((record.run.state == RunState::Cancelling).then_some(record.run));
            }
            let repository = Path::new(&record.run.repository_id);
            self.scope.require_granted_common_directory(repository)?;
            let source = record.source_worktree_path.as_deref().ok_or_else(persistence)?;
            self.scope.validate_stored_repository_grant(Path::new(source), repository)?;
            cancel.cancel();
            match transition_record_async(
                self.store.as_ref(),
                &record,
                RunTransition::CancelRequested,
            )
            .await
            {
                Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {}
                requested => return requested.map(Some),
            }
        }
        Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }))
    }

    pub(super) async fn cleanup_paused_cancel(&self, paused: &AgentRunRecord) -> Result<AgentRun> {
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

pub(super) fn has_owner(state: RunState) -> bool {
    matches!(
        state,
        RunState::Preparing | RunState::Running | RunState::Pausing | RunState::Cancelling
    )
}
