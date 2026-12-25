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
}
