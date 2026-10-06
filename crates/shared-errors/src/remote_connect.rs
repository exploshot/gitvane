#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteConnectPhase {
    Capability,
    Upload,
    Preparation,
    Launch,
    Authentication,
    Catalog,
    Shutdown,
}

#[derive(Debug, thiserror::Error)]
pub enum RemoteConnectError {
    #[error("invalid remote connection intent field: {field}")]
    InvalidIntent { field: &'static str },
    #[error("remote connection intent exceeds its byte limit")]
    InputTooLarge,
    #[error("remote host capabilities are unsupported or invalid")]
    UnsupportedHost,
    #[error("remote host has no recorded deployment consent")]
    ConsentMissing,
    #[error("recorded deployment consent does not cover the offered artifacts and resources")]
    ConsentArtifactUnapproved,
    #[error("recorded deployment consent could not be read")]
    ConsentUnreadable,
    #[error("remote guest resource bundle is unavailable or failed digest verification")]
    ResourceBundleUnavailable,
    #[error("SSH configuration reported an invalid destination port: {source}")]
    InvalidSshPort {
        #[source]
        source: std::num::ParseIntError,
    },
    #[error("remote connection artifact failed validation: {0}")]
    Artifact(#[from] crate::DaemonArtifactError),
    #[error("remote daemon preparation failed: {0}")]
    Preparation(#[from] crate::DaemonBootstrapError),
    #[error("remote forwarding failed: {0}")]
    Tunnel(#[from] crate::SshTunnelError),
    #[error("remote authenticated protocol failed: {0}")]
    Protocol(#[from] crate::Error),
    #[error("remote daemon version differs from the selected artifact")]
    VersionMismatch,
    #[error("remote connection catalog does not match the requested connection")]
    InvalidCatalog,
    #[error("remote event does not belong to the registered endpoint")]
    InvalidEvent,
    #[error("remote connection {phase:?} operation {operation} failed: {source}")]
    Io { phase: RemoteConnectPhase, operation: &'static str, source: std::io::Error },
    #[error("remote connection {phase:?} exceeded its deadline")]
    Timeout { phase: RemoteConnectPhase },
    #[error("remote connection {phase:?} output exceeded its byte limit")]
    OutputTooLarge { phase: RemoteConnectPhase },
    #[error("remote connection {phase:?} process exited with status {code:?}")]
    Exited { phase: RemoteConnectPhase, code: Option<i32> },
    #[error("remote host key changed during {phase:?}")]
    HostKeyChanged { phase: RemoteConnectPhase },
    #[error("remote host key could not be verified during {phase:?}")]
    HostKeyUnverified { phase: RemoteConnectPhase },
    #[error("remote SSH authentication was refused during {phase:?}")]
    AuthenticationRefused { phase: RemoteConnectPhase },
    #[error("remote host was unreachable during {phase:?}")]
    HostUnreachable { phase: RemoteConnectPhase },
    #[error("remote connection was cancelled")]
    Cancelled,
    #[error("remote launcher supervisor stopped before ownership was discharged")]
    SupervisorStopped,
    #[error("retained remote cleanup error limit reached")]
    CleanupRetentionLimitReached,
    #[error("remote connection failed ({primary}); cleanup also failed ({cleanup})")]
    CleanupFailed {
        #[source]
        primary: Box<RemoteConnectError>,
        cleanup: Box<RemoteConnectError>,
    },
    #[error("remote staging cleanup at {path} failed: {source}")]
    StagingCleanup { path: String, source: Box<RemoteConnectError> },
}
