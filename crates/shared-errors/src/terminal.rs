use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TerminalError {
    #[error("no usable login shell is configured for this account")]
    ShellMissing,
    #[error("terminal working folder for '{operation}' is unavailable: {kind:?}")]
    DirectoryUnavailable { operation: &'static str, kind: io::ErrorKind },
    #[error("terminal pseudo terminal '{operation}' failed: {kind:?}")]
    Pty { operation: &'static str, kind: io::ErrorKind },
    #[error("terminal shell '{operation}' failed: {kind:?}")]
    Spawn { operation: &'static str, kind: io::ErrorKind },
    #[error("terminal input queue is full")]
    InputQueueFull,
    #[error("the terminal session has ended")]
    Ended,
    #[error("terminal search query is invalid")]
    InvalidSearch,
    #[error("terminal grid size is invalid")]
    InvalidGridSize,
    #[error("terminal text requires paste confirmation")]
    TextRequiresConfirmation,
    #[error("terminal paste needing confirmation is too large to preview")]
    PasteTooLarge,
    #[error("this image has no terminal")]
    NoGuestImageSupport,
    #[error("the run has no running agent to open a terminal beside")]
    RunNotReady,
    #[error("the run ended")]
    RunEnded,
    #[error("the run already has a terminal")]
    ShellBusy,
    #[error("the run's virtual machine could not start a shell")]
    GuestShellFailed,
    #[error("the run has no virtual machine")]
    NoMicroVm,
    #[error("another process owns the run's virtual machine")]
    NotThisProcess,
    #[error("the run was taken over in a GitVane terminal that is still open; resume it there")]
    TakenOver,
}
