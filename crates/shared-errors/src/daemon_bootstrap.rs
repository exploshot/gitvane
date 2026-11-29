pub const DAEMON_BOOTSTRAP_REFUSAL_MARKER: &str = "GitVane daemon refused bootstrap preparation";

#[derive(Debug, thiserror::Error)]
pub enum DaemonBootstrapError {
    #[error("bootstrap input exceeds its byte limit")]
    InputTooLarge,
    #[error("bootstrap secret frame is invalid")]
    InvalidFrame,
    #[error("bootstrap request or receipt is invalid")]
    InvalidMessage,
    #[error("bootstrap schema is unsupported")]
    UnsupportedSchema,
    #[error("bootstrap path or session identifier is invalid")]
    InvalidPath,
    #[error("bootstrap repository list is invalid")]
    InvalidRepositories,
    #[error("bootstrap socket path exceeds the supported byte limit")]
    SocketPathTooLong,
    #[error("bootstrap SSH_AUTH_SOCK is absent or differs from the configured host agent socket")]
    HostAgentEnvironmentMismatch,
    #[error("bootstrap artifact validation failed: {0}")]
    Artifact(#[from] crate::DaemonArtifactError),
    #[error("bootstrap artifact does not match this executable or target")]
    ExecutableMismatch,
    #[error("bootstrap resource ownership, mode, or type is unsafe")]
    UnsafeResource,
    #[error("unsafe bootstrap ancestor {}: {reason} (uid {uid}, mode {mode:o})", .path.display())]
    UnsafeAncestry { path: std::path::PathBuf, reason: &'static str, uid: u32, mode: u32 },
    #[error("bootstrap destination already exists with conflicting state")]
    Conflict,
    #[error("owned remote data directory is held by another daemon")]
    OwnedRemoteDataBusy,
    #[error("daemon connection task failed: {reason}")]
    ConnectionTaskFailed { reason: String },
    #[error("bootstrap process exited{}: {reason}", exit_status_suffix(*.code))]
    ProcessRefused { code: Option<i32>, reason: String },
    #[error("bootstrap operation {operation} failed: {source}")]
    Io { operation: &'static str, source: std::io::Error },
    #[error("bootstrap failed ({primary}); cleanup also failed ({cleanup})")]
    CleanupFailed {
        #[source]
        primary: Box<DaemonBootstrapError>,
        cleanup: Box<DaemonBootstrapError>,
    },
}

pub(crate) fn exit_status_suffix(code: Option<i32>) -> String {
    match code {
        Some(code) => format!(" with status {code}"),
        None => " without a status".to_owned(),
    }
}
