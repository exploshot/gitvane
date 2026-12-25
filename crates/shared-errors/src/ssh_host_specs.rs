#[derive(Debug, Clone, thiserror::Error)]
pub enum SshHostSpecsError {
    #[error("invalid remote host specs request field: {field}")]
    InvalidRequest { field: &'static str },
    #[error("remote host specs probe operation {operation} failed: {source}")]
    Io { operation: &'static str, source: std::sync::Arc<std::io::Error> },
    #[error("the remote host could not be reached{hint}")]
    HostUnreachable { hint: &'static str },
    #[error("authentication with the remote host failed")]
    AuthenticationFailed,
    #[error("the remote host key is not present in the known-hosts file")]
    HostKeyUnverified,
    #[error("the ssh known-hosts file cannot be used: {reason}")]
    HostTrustUnusable { reason: &'static str },
    #[error("the remote ssh session failed{}", .tail.suffix())]
    SessionFailed { tail: crate::StderrTail },
    #[error("the remote host lacks the tools required to report host specs")]
    UnsupportedHost,
    #[error("remote host specs probe exceeded its deadline")]
    Timeout,
    #[error("remote host specs probe child or pipe cleanup exceeded its deadline")]
    CleanupTimeout,
    #[error("remote host specs probe supervisor stopped unexpectedly")]
    SupervisorStopped,
    #[error("remote host specs probe produced output that could not be parsed")]
    MalformedOutput,
    #[error("remote host specs probe exited with an unexpected status")]
    UnexpectedExit,
    #[error("remote host specs probe output exceeded its size limit")]
    OutputTooLarge,
}
