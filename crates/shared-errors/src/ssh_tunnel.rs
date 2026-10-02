#[derive(Debug, thiserror::Error)]
pub enum SshTunnelError {
    #[error("invalid SSH tunnel configuration field: {field}")]
    InvalidConfig { field: &'static str },
    #[error("SSH tunnel operation {operation} failed: {source}")]
    Io { operation: &'static str, source: std::io::Error },
    #[error("SSH tunnel requires an active asynchronous runtime")]
    NoRuntime,
    #[error("SSH exited before its forwarding socket was ready (status {code:?})")]
    Exited { code: Option<i32> },
    #[error("SSH forwarding startup timed out")]
    StartTimeout,
    #[error("SSH child cleanup did not finish within its deadline")]
    CleanupTimeout,
    #[error("SSH child kill failed ({kill}); cleanup also failed ({cleanup})")]
    KillAndCleanupFailed { kill: std::io::Error, cleanup: Box<SshTunnelError> },
    #[error("SSH child supervisor stopped unexpectedly")]
    SupervisorStopped,
}
