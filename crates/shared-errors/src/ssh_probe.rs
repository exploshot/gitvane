#[derive(Debug, thiserror::Error)]
pub enum SshProbeError {
    #[error("invalid SSH probe configuration field: {field}")]
    InvalidConfig { field: &'static str },
    #[error("SSH probe operation {operation} failed: {source}")]
    Io { operation: &'static str, source: std::io::Error },
    #[error("SSH probe requires an active asynchronous runtime")]
    NoRuntime,
    #[error("SSH probe exceeded its deadline")]
    Timeout,
    #[error("SSH probe was cancelled")]
    Cancelled,
    #[error("SSH probe child or pipe cleanup exceeded its deadline")]
    CleanupTimeout,
    #[error("SSH probe supervisor stopped unexpectedly")]
    SupervisorStopped,
    #[error("SSH probe stdout exceeded its byte limit")]
    OutputTooLarge,
    #[error("SSH probe returned an invalid daemon identity")]
    InvalidIdentity,
    #[error("SSH probe exited unsuccessfully (status {code:?})")]
    Exited { code: Option<i32>, stderr: Vec<u8>, stderr_truncated: bool },
}
