use super::*;
use shared_errors::TerminalError;

pub const TERMINAL_USE_ARTIFACT_KIND: &str = "terminal-used";
const TERMINAL_USE_NOTE: &str = "A person opened a terminal in this run's virtual machine. Changes made there are part of the run's result.\n";
pub const PERSON_LEASE_OWNER: &str = "open GitVane terminal";
const HOLD_ATTEMPTS: usize = 20;
const HOLD_RETRY: std::time::Duration = std::time::Duration::from_millis(100);
const TAKE_OVER_NOTE: &str =
    "A person took over this run: the agent was paused and a terminal opened in its folder.\n";

fn terminal_refusal(reason: TerminalError) -> Error {
    Error::Terminal { reason }
}

pub fn vm_terminal_availability(state: RunState, isolation: Option<IsolationClass>) -> Result<()> {
    if isolation != Some(IsolationClass::MicroVm) {
        return Err(terminal_refusal(TerminalError::NoMicroVm));
    }
    match state {
        RunState::Running => Ok(()),
        RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::Cancelling => {
            Err(terminal_refusal(TerminalError::RunEnded))
        }
        RunState::Queued
        | RunState::WaitingForAccount
        | RunState::Preparing
        | RunState::Idle
        | RunState::Pausing
        | RunState::Paused
        | RunState::RecoveryBlocked => Err(terminal_refusal(TerminalError::RunNotReady)),
    }
}

impl RunServices {
    pub async fn open_vm_terminal(&self, run_id: AgentRunId, size: VmShellSize) -> Result<VmShell> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        vm_terminal_availability(record.run.state, record.run.actual_isolation)?;
        let handle = self.live.lock().await.get(&run_id).map(|live| Arc::clone(&live.handle));
        let (Some(handle), Some(fence)) = (handle, record.lease_fence) else {
            return Err(terminal_refusal(TerminalError::NotThisProcess));
        };
        let history = self
            .history_root
            .as_deref()
            .ok_or_else(|| terminal_refusal(TerminalError::NotThisProcess))?;
        let fence = RepositoryLeaseFence::new(fence).map_err(|_| persistence())?;
        let shell = handle.open_shell(fence, size).await?;
        self.record_person_use(history, run_id, TERMINAL_USE_NOTE).await?;
        Ok(shell)
    }

    async fn record_person_use(
        &self,
        history: &Path,
        run_id: AgentRunId,
        note: &str,
    ) -> Result<()> {
        let used_at_ms = now_ms()?;
        self.store
            .write_agent_artifact(
                history,
                run_id,
                None,
                format!("{TERMINAL_USE_ARTIFACT_KIND}-{used_at_ms}"),
                note.as_bytes().to_vec(),
                used_at_ms,
            )
            .await?;
        Ok(())
    }

    pub async fn take_over(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if record.run.actual_isolation != Some(IsolationClass::Host) {
            return Err(terminal_refusal(TerminalError::RunNotReady));
        }
        let history = self
            .history_root
            .as_deref()
            .ok_or_else(|| terminal_refusal(TerminalError::NotThisProcess))?;
        let run = self.pause(run_id, revision).await?;
        if run.state != RunState::Paused {
            return Err(terminal_refusal(TerminalError::RunNotReady));
        }
        let taken_here = self.hold_run_folder(&record).await?;
        let recorded = self.record_take_over(history, run_id).await;
        if taken_here && recorded.is_err() {
            self.give_back(run_id)?;
        }
        recorded
    }

    async fn record_take_over(&self, history: &Path, run_id: AgentRunId) -> Result<AgentRun> {
        let run = self.store.get_agent_run(run_id).await?.run;
        if run.state != RunState::Paused {
            return Err(terminal_refusal(TerminalError::RunNotReady));
        }
        self.record_person_use(history, run_id, TAKE_OVER_NOTE).await?;
        Ok(run)
    }

    async fn hold_run_folder(&self, record: &AgentRunRecord) -> Result<bool> {
        let run_id = record.run.run_id;
        if self.taken_over.lock().map_err(|_| persistence())?.contains_key(&run_id) {
            return Ok(false);
        }
        let mut attempts = 1;
        let mut permit = loop {
            match self.acquire_run_folder(record, PERSON_LEASE_OWNER) {
                Ok(permit) => break permit,
                Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } })
                    if attempts < HOLD_ATTEMPTS =>
                {
                    attempts += 1;
                    tokio::time::sleep(HOLD_RETRY).await;
                }
                Err(error) => return Err(error),
            }
        };
        permit.release_checkout_coordination().map_err(|_| persistence())?;
        self.taken_over.lock().map_err(|_| persistence())?.insert(run_id, permit);
        Ok(true)
    }

    pub fn give_back(&self, run_id: AgentRunId) -> Result<()> {
        self.taken_over.lock().map_err(|_| persistence())?.remove(&run_id);
        Ok(())
    }

    pub(super) fn refuse_while_taken_over(&self, record: &AgentRunRecord) -> Result<()> {
        let held = self
            .run_folder_holder(record)?
            .is_some_and(|lease| lease.holder().owner() == PERSON_LEASE_OWNER);
        if held {
            return Err(terminal_refusal(TerminalError::TakenOver));
        }
        Ok(())
    }
}
