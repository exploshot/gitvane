use super::*;
use crate::lease_gate::QUEUED_RUN_OWNER_PREFIX;

#[derive(Default)]
pub(super) struct WaitingRuns {
    seen: HashSet<AgentRunId>,
    held: HashMap<AgentRunId, Arc<RepositoryLocalLeasePermit>>,
}

pub(super) fn is_waiting(state: RunState) -> bool {
    matches!(state, RunState::Queued | RunState::WaitingForAccount)
}

fn queued_owner(run_id: AgentRunId) -> String {
    format!("{QUEUED_RUN_OWNER_PREFIX}{run_id}")
}

impl RunServices {
    fn waiting_runs(&self) -> Result<std::sync::MutexGuard<'_, WaitingRuns>> {
        self.waiting.lock().map_err(|_| persistence())
    }

    pub(super) fn mark_own_run(&self, run_id: AgentRunId) -> Result<()> {
        self.waiting_runs()?.seen.insert(run_id);
        Ok(())
    }

    pub(super) async fn claim_waiting(&self, record: &AgentRunRecord) -> Result<bool> {
        let run_id = record.run.run_id;
        let seen = {
            let waiting = self.waiting_runs()?;
            if waiting.held.contains_key(&run_id) {
                return Ok(true);
            }
            waiting.seen.contains(&run_id)
        };
        if self.admit_record(record).is_err() || self.admit_source(record).is_err() {
            return Ok(!self.waiting_elsewhere(record)?);
        }
        let abandoned = !seen && self.is_left_behind(record).await;
        if !seen && !abandoned {
            return Ok(false);
        }
        let mut permit = match self.acquire_run_folder(record, &queued_owner(run_id)) {
            Ok(permit) => permit,
            Err(error) => {
                tracing::debug!(%error, "a waiting agent run could not be claimed");
                return Ok(!abandoned && !self.waiting_elsewhere(record)?);
            }
        };
        permit.release_checkout_coordination().map_err(|_| persistence())?;
        if abandoned {
            permit = match self.end_abandoned(record, permit).await {
                Ok(Some(kept)) => kept,
                Ok(None) => return Ok(false),
                Err(error) => {
                    tracing::warn!(%error, "an abandoned agent run could not be ended");
                    return Ok(false);
                }
            };
        }
        self.keep_waiting(run_id, Arc::new(permit))?;
        self.mark_own_run(run_id)?;
        Ok(true)
    }

    async fn end_abandoned(
        &self,
        record: &AgentRunRecord,
        permit: RepositoryLocalLeasePermit,
    ) -> Result<Option<RepositoryLocalLeasePermit>> {
        if !self.never_alone(record).await? {
            return Ok(Some(permit));
        }
        let failed = RunTransition::Failed(RunFailure::AppClosed);
        let ended = self.terminal_transition(record, failed).await?;
        drop(permit);
        self.retain_active_worktree(ended).await?;
        Ok(None)
    }

    async fn never_alone(&self, record: &AgentRunRecord) -> Result<bool> {
        let antigravity = model_family(AccountToolKind::Antigravity);
        let package = self.account_package(record)?;
        let run_id = record.run.run_id.to_hex();
        Ok(package.is_some_and(|package| package.model_family == antigravity)
            || self.store.get_flow_execution_for_run(run_id).await?.is_some())
    }

    pub(super) async fn hold_waiting(&self, run_id: AgentRunId) -> Result<()> {
        self.mark_own_run(run_id)?;
        let record = self.store.get_agent_run(run_id).await?;
        if is_waiting(record.run.state) {
            self.claim_waiting(&record).await?;
        }
        Ok(())
    }

    pub(super) fn waiting_elsewhere(&self, record: &AgentRunRecord) -> Result<bool> {
        if self.waiting_runs()?.held.contains_key(&record.run.run_id) {
            return Ok(false);
        }
        match self.run_folder_holder(record) {
            Ok(holder) => Ok(holder
                .is_some_and(|lease| lease.holder().owner() == queued_owner(record.run.run_id))),
            Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => Ok(false),
            Err(error) => {
                tracing::warn!(%error, "the holder of a waiting agent run is unknown");
                Ok(true)
            }
        }
    }

    pub(super) async fn is_left_behind(&self, record: &AgentRunRecord) -> bool {
        match self.left_behind(record).await {
            Ok(left) => left,
            Err(error) => {
                tracing::warn!(%error, "the owner of a waiting agent run is unknown");
                false
            }
        }
    }

    async fn left_behind(&self, record: &AgentRunRecord) -> Result<bool> {
        if self.run_folder_holder(record)?.is_some() {
            return Ok(false);
        }
        if self.owner_is_gone(record)? {
            return Ok(true);
        }
        Ok(record.run.updated_at_ms < self.started_at_ms && !self.never_alone(record).await?)
    }

    fn owner_is_gone(&self, record: &AgentRunRecord) -> Result<bool> {
        let owner = queued_owner(record.run.run_id);
        if self.last_run_folder_lease(record)?.is_some_and(|lease| lease.holder().owner() == owner)
        {
            return Ok(true);
        }
        let Some(data) = self.store.database_path().parent() else { return Ok(false) };
        Ok(store::durable_store_holders(data)?.iter().all(|process| *process == std::process::id()))
    }

    pub(super) fn take_waiting(
        &self,
        run_id: AgentRunId,
    ) -> Result<Option<Arc<RepositoryLocalLeasePermit>>> {
        Ok(self.waiting_runs()?.held.remove(&run_id))
    }

    pub(super) fn keep_waiting(
        &self,
        run_id: AgentRunId,
        permit: Arc<RepositoryLocalLeasePermit>,
    ) -> Result<()> {
        self.waiting_runs()?.held.insert(run_id, permit);
        Ok(())
    }

    pub(super) async fn release_settled_waiting(&self) -> Result<()> {
        let held: Vec<AgentRunId> = self.waiting_runs()?.held.keys().copied().collect();
        for run_id in held {
            match self.store.get_agent_run(run_id).await {
                Ok(record) if is_waiting(record.run.state) => {}
                Ok(_) | Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => {
                    self.take_waiting(run_id)?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
