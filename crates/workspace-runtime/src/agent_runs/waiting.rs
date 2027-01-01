use super::*;
use crate::lease_gate::QUEUED_RUN_OWNER_PREFIX;

#[derive(Default)]
pub(super) struct WaitingRuns {
    seen: HashSet<AgentRunId>,
    held: HashMap<AgentRunId, RepositoryLocalLeasePermit>,
}

pub(super) enum WaitingClaim {
    Here,
    Abandoned,
    Elsewhere,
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

    pub(super) fn claim_waiting(&self, record: &AgentRunRecord) -> Result<WaitingClaim> {
        let run_id = record.run.run_id;
        let seen = {
            let waiting = self.waiting_runs()?;
            if waiting.held.contains_key(&run_id) {
                return Ok(WaitingClaim::Here);
            }
            waiting.seen.contains(&run_id)
        };
        if self.admit_record(record).is_err() || self.admit_source(record).is_err() {
            return self.unclaimed(record);
        }
        let abandoned = !seen && self.was_held_waiting(record)?;
        match self.acquire_run_folder(record, &queued_owner(run_id)) {
            Ok(mut permit) => {
                permit.release_checkout_coordination().map_err(|_| persistence())?;
                let mut waiting = self.waiting_runs()?;
                waiting.seen.insert(run_id);
                waiting.held.insert(run_id, permit);
                Ok(if abandoned { WaitingClaim::Abandoned } else { WaitingClaim::Here })
            }
            Err(error) => {
                tracing::debug!(%error, "a waiting agent run could not be claimed");
                self.unclaimed(record)
            }
        }
    }

    pub(super) async fn proceeds_with_waiting(&self, record: &AgentRunRecord) -> Result<bool> {
        Ok(match self.claim_waiting(record)? {
            WaitingClaim::Here => true,
            WaitingClaim::Abandoned => self.end_if_antigravity(record).await?.is_none(),
            WaitingClaim::Elsewhere => false,
        })
    }

    fn unclaimed(&self, record: &AgentRunRecord) -> Result<WaitingClaim> {
        Ok(if self.waiting_elsewhere(record)? {
            WaitingClaim::Elsewhere
        } else {
            WaitingClaim::Here
        })
    }

    pub(super) async fn hold_waiting(&self, run_id: AgentRunId) -> Result<()> {
        let record = self.store.get_agent_run(run_id).await?;
        if is_waiting(record.run.state) {
            self.claim_waiting(&record)?;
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
            Err(error) => Err(error),
        }
    }

    pub(super) fn was_held_waiting(&self, record: &AgentRunRecord) -> Result<bool> {
        Ok(self
            .last_run_folder_lease(record)?
            .is_some_and(|lease| lease.holder().owner() == queued_owner(record.run.run_id)))
    }

    pub(super) fn take_waiting(
        &self,
        run_id: AgentRunId,
    ) -> Result<Option<RepositoryLocalLeasePermit>> {
        Ok(self.waiting_runs()?.held.remove(&run_id))
    }

    pub(super) fn keep_waiting(
        &self,
        run_id: AgentRunId,
        permit: RepositoryLocalLeasePermit,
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

    pub(super) async fn end_if_antigravity(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<AgentRun>> {
        let antigravity = model_family(AccountToolKind::Antigravity);
        if !self
            .account_package(record)
            .is_ok_and(|package| package.is_some_and(|package| package.model_family == antigravity))
        {
            return Ok(None);
        }
        let failed = RunTransition::Failed(RunFailure::AppClosed);
        let ended = self.terminal_transition(record, failed).await?;
        self.take_waiting(record.run.run_id)?;
        self.retain_active_worktree(ended).await.map(Some)
    }
}
