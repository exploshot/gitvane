use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitvane_terminal::{ChannelEvent, ChannelInput, ChannelOutput, GridSize, Session};
use shared_errors::{Error, Result, TerminalError};
use workspace_runtime::agent_runs::{
    RunWatch, RunWatchStep, VmShell, VmShellEvent, VmShellInput, VmShellOutput, VmShellSize,
};

use crate::theme;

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

struct WatchOutput {
    watch: RunWatch,
    closed: Arc<AtomicBool>,
}

impl ChannelOutput for WatchOutput {
    fn next_event(&mut self) -> Result<ChannelEvent> {
        while !self.closed.load(Ordering::Acquire) {
            match self.watch.step()? {
                RunWatchStep::Output(text) => {
                    return Ok(ChannelEvent::Output(text.replace('\n', "\r\n").into_bytes()));
                }
                RunWatchStep::Waiting => std::thread::sleep(theme::TERMINAL_WATCH_POLL),
                RunWatchStep::Ended => break,
            }
        }
        Ok(ChannelEvent::RunEnded)
    }
}

struct DiscardedInput {
    closed: Arc<AtomicBool>,
}

impl ChannelInput for DiscardedInput {
    fn send(&self, _: &[u8]) -> Result<()> {
        Ok(())
    }

    fn resize(&self, _: GridSize) -> Result<()> {
        Ok(())
    }

    fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::Release);
        Ok(())
    }
}

pub fn watch_session(watch: RunWatch, size: GridSize) -> Result<Session> {
    let closed = Arc::new(AtomicBool::new(false));
    Session::attach(
        size,
        PathBuf::from(MACHINE_WORKTREE),
        Box::new(WatchOutput { watch, closed: Arc::clone(&closed) }),
        Arc::new(DiscardedInput { closed }),
    )
}
