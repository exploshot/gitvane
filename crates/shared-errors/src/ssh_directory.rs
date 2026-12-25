#[derive(Debug, thiserror::Error)]
pub enum SshDirectoryError {
    #[error("invalid remote directory request field: {field}")]
    InvalidRequest { field: &'static str },
    #[error("remote directory listing operation {operation} failed: {source}")]
    Io { operation: &'static str, source: std::io::Error },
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
    #[error("the remote directory does not exist")]
    DirectoryMissing,
    #[error("the remote directory could not be read: permission denied")]
    PermissionDenied,
    #[error("the remote host refused the requested path")]
    PathRefused,
    #[error("the remote host lacks the tools required to enumerate a directory")]
    UnsupportedHost,
    #[error("the remote directory enumeration did not complete")]
    ListingIncomplete,
    #[error("remote directory listing exceeded its deadline")]
    Timeout,
    #[error("remote directory listing child or pipe cleanup exceeded its deadline")]
    CleanupTimeout,
    #[error("remote directory listing supervisor stopped unexpectedly")]
    SupervisorStopped,
    #[error("remote directory listing produced output that could not be framed")]
    MalformedOutput,
    #[error("remote directory listing exited with an unexpected status")]
    UnexpectedExit,
}
