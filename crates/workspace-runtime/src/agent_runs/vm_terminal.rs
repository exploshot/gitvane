use super::*;
use shared_errors::TerminalError;

pub const TERMINAL_USE_ARTIFACT_KIND: &str = "terminal-used";
const TERMINAL_USE_NOTE: &str = "A person opened a terminal in this run's virtual machine. Changes made there are part of the run's result.\n";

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
        let opened_at_ms = now_ms()?;
        self.store
            .write_agent_artifact(
                history,
                run_id,
                None,
                format!("{TERMINAL_USE_ARTIFACT_KIND}-{opened_at_ms}"),
                TERMINAL_USE_NOTE.as_bytes().to_vec(),
                opened_at_ms,
            )
            .await?;
        Ok(shell)
    }
}
