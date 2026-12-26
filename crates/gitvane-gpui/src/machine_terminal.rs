use std::path::PathBuf;
use std::sync::Arc;

use gitvane_terminal::{ChannelEvent, ChannelInput, ChannelOutput, GridSize, Session};
use shared_errors::{Error, Result, TerminalError};
use workspace_runtime::agent_runs::{
    VmShell, VmShellEvent, VmShellInput, VmShellOutput, VmShellSize,
};

pub const MACHINE_WORKTREE: &str = "/worktree";

struct MachineOutput(VmShellOutput);

impl ChannelOutput for MachineOutput {
    fn next_event(&mut self) -> Result<ChannelEvent> {
        match self.0.next_event() {
            Ok(VmShellEvent::Output(bytes)) => Ok(ChannelEvent::Output(bytes)),
            Ok(VmShellEvent::Exited(code)) => Ok(ChannelEvent::Exited { code }),
            Ok(VmShellEvent::RunEnded) | Err(Error::Terminal { reason: TerminalError::Ended }) => {
                Ok(ChannelEvent::RunEnded)
            }
            Err(error) => Err(error),
        }
    }
}

struct MachineInput(VmShellInput);

impl ChannelInput for MachineInput {
    fn send(&self, bytes: &[u8]) -> Result<()> {
        self.0.send(bytes)
    }

    fn resize(&self, size: GridSize) -> Result<()> {
        self.0.resize(machine_size(size))
    }

    fn close(&self) -> Result<()> {
        self.0.close()
    }
}

pub fn machine_size(size: GridSize) -> VmShellSize {
    VmShellSize { rows: size.rows, columns: size.columns }
}

pub fn machine_session(shell: VmShell, size: GridSize) -> Result<Session> {
    Session::attach(
        size,
        PathBuf::from(MACHINE_WORKTREE),
        Box::new(MachineOutput(shell.output)),
        Arc::new(MachineInput(shell.input)),
    )
}
