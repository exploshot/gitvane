use crate::daemon_bootstrap::exit_status_suffix;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteConnectPhase {
    Capability,
    Upload,
    Preparation,
    Launch,
    Tunnel,
    Authentication,
    Catalog,
    Shutdown,
}

impl std::fmt::Display for RemoteConnectPhase {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Capability => "capability",
            Self::Upload => "upload",
            Self::Preparation => "preparation",
            Self::Launch => "launch",
            Self::Tunnel => "tunnel",
            Self::Authentication => "authentication",
            Self::Catalog => "catalog",
            Self::Shutdown => "shutdown",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteConnectDiagnostics {
    pub host: String,
    pub elapsed: std::time::Duration,
    pub budget: Option<std::time::Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AppArmorCause {
    #[error(
        "the profile is not loaded; install the GitVane profile as /etc/apparmor.d/gitvane on the target host and load it with apparmor_parser -r"
    )]
    ProfileNotLoaded,
    #[error("aa-exec is not installed; install the AppArmor utilities on the target host")]
    ExecMissing,
}

#[derive(Debug, thiserror::Error)]
pub enum RemoteConnectError {
    #[error("invalid remote connection intent field: {field}")]
    InvalidIntent { field: &'static str },
    #[error("remote connection intent exceeds its byte limit")]
    InputTooLarge,
    #[error("remote host capabilities are unsupported or invalid")]
    UnsupportedHost,
    #[error("remote AppArmor profile {profile} is unavailable: {cause}")]
    AppArmorProfileUnavailable { profile: &'static str, cause: AppArmorCause },
    #[error("remote packaged resource {path} is missing or untrusted")]
    ResourceDirectoryUnavailable { path: &'static str },
    #[error("{}", .source.staging_failure_detail_in(.host, .phase))]
    ResourceStagingFailed {
        host: String,
        phase: RemoteConnectPhase,
        source: std::sync::Arc<RemoteConnectError>,
    },
    #[error("remote host has no recorded deployment consent")]
    ConsentMissing,
    #[error("recorded deployment consent does not cover the offered artifacts and resources")]
    ConsentArtifactUnapproved,
    #[error("recorded deployment consent could not be read")]
    ConsentUnreadable,
    #[error("remote guest resource bundle is unavailable")]
    ResourceBundleUnavailable,
    #[error("remote guest resource bundle failed digest verification")]
    ResourceBundleFailedVerification,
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
    #[error("remote connection {phase} operation {operation} failed: {source}")]
    Io { phase: RemoteConnectPhase, operation: &'static str, source: std::io::Error },
    #[error("remote connection {phase} exceeded its deadline")]
    Timeout { phase: RemoteConnectPhase, budget: std::time::Duration },
    #[error("remote connection {phase} output exceeded its byte limit")]
    OutputTooLarge { phase: RemoteConnectPhase },
    #[error("remote connection {phase} process exited{}", exit_status_suffix(*.code))]
    Exited { phase: RemoteConnectPhase, code: Option<i32> },
    #[error("remote launcher exited")]
    LauncherExited,
    #[error("remote host key changed during {phase}")]
    HostKeyChanged { phase: RemoteConnectPhase },
    #[error("remote host key could not be verified during {phase}")]
    HostKeyUnverified { phase: RemoteConnectPhase },
    #[error("remote SSH authentication was refused during {phase}")]
    AuthenticationRefused { phase: RemoteConnectPhase },
    #[error("remote host was unreachable during {phase}")]
    HostUnreachable { phase: RemoteConnectPhase },
    #[error("remote ssh session failed during {phase}{}", .tail.suffix())]
    SessionFailed { phase: RemoteConnectPhase, tail: crate::StderrTail },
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
    #[error(
        "{source} (host {}, elapsed {} ms){}",
        .diagnostics.host,
        .diagnostics.elapsed.as_millis(),
        .source.local_network_hint(&.diagnostics.host)
    )]
    Diagnosed { diagnostics: Box<RemoteConnectDiagnostics>, source: Box<RemoteConnectError> },
}

impl RemoteConnectError {
    pub fn diagnosed(self, diagnostics: RemoteConnectDiagnostics) -> Self {
        match self {
            Self::Diagnosed { .. } => self,
            source => {
                Self::Diagnosed { diagnostics: Box::new(diagnostics), source: Box::new(source) }
            }
        }
    }
    pub fn without_diagnostics(&self) -> &Self {
        match self {
            Self::Diagnosed { source, .. } => source.without_diagnostics(),
            other => other,
        }
    }
    fn local_network_hint(&self, host: &str) -> &'static str {
        match self.without_diagnostics() {
            Self::HostUnreachable { .. } => {
                crate::local_network_hint(host, crate::TransportCause::Unreachable)
            }
            _ => "",
        }
    }
    pub fn into_undiagnosed(self) -> Self {
        match self {
            Self::Diagnosed { source, .. } => source.into_undiagnosed(),
            other => other,
        }
    }
    pub fn is_timeout(&self) -> bool {
        match self {
            Self::Timeout { .. } | Self::Tunnel(crate::SshTunnelError::StartTimeout) => true,
            Self::CleanupFailed { primary, .. } => primary.is_timeout(),
            Self::StagingCleanup { source, .. } | Self::Diagnosed { source, .. } => {
                source.is_timeout()
            }
            _ => false,
        }
    }
    pub fn is_artifact_mismatch(&self) -> bool {
        match self {
            Self::VersionMismatch
            | Self::Protocol(
                crate::Error::RemoteProtocolVersionMismatch { .. }
                | crate::Error::RemoteDaemonArtifactIncompatible { .. },
            ) => true,
            Self::CleanupFailed { primary, .. } => primary.is_artifact_mismatch(),
            Self::StagingCleanup { source, .. } | Self::Diagnosed { source, .. } => {
                source.is_artifact_mismatch()
            }
            Self::ResourceStagingFailed { source, .. } => source.is_artifact_mismatch(),
            _ => false,
        }
    }
    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Cancelled => true,
            Self::CleanupFailed { primary, .. } => primary.is_cancelled(),
            Self::StagingCleanup { source, .. } | Self::Diagnosed { source, .. } => {
                source.is_cancelled()
            }
            _ => false,
        }
    }
    pub fn staging_failure_detail_in(&self, host: &str, phase: &RemoteConnectPhase) -> String {
        format!("resource staging on {host} failed in the {phase} phase: {self}")
    }
    pub fn phase(&self) -> RemoteConnectPhase {
        match self {
            Self::ResourceStagingFailed { phase, .. }
            | Self::Io { phase, .. }
            | Self::Timeout { phase, .. }
            | Self::OutputTooLarge { phase }
            | Self::Exited { phase, .. }
            | Self::HostKeyChanged { phase }
            | Self::HostKeyUnverified { phase }
            | Self::AuthenticationRefused { phase }
            | Self::HostUnreachable { phase }
            | Self::SessionFailed { phase, .. } => *phase,
            Self::StagingCleanup { source, .. } => source.phase(),
            Self::CleanupFailed { primary, .. } => primary.phase(),
            Self::Diagnosed { source, .. } => source.phase(),
            Self::Preparation(_) => RemoteConnectPhase::Preparation,
            Self::Tunnel(_) => RemoteConnectPhase::Tunnel,
            Self::InvalidIntent { .. }
            | Self::InputTooLarge
            | Self::UnsupportedHost
            | Self::AppArmorProfileUnavailable { .. }
            | Self::ResourceDirectoryUnavailable { .. }
            | Self::ConsentMissing
            | Self::ConsentArtifactUnapproved
            | Self::ConsentUnreadable
            | Self::ResourceBundleUnavailable
            | Self::ResourceBundleFailedVerification
            | Self::InvalidSshPort { .. }
            | Self::Artifact(_)
            | Self::Protocol(_)
            | Self::VersionMismatch
            | Self::InvalidCatalog
            | Self::InvalidEvent
            | Self::LauncherExited
            | Self::Cancelled
            | Self::SupervisorStopped
            | Self::CleanupRetentionLimitReached => RemoteConnectPhase::Upload,
        }
    }

    pub fn typed_code_class(&self) -> (&'static str, crate::ErrorClass) {
        use crate::ErrorClass as Class;
        match self {
            Self::InvalidIntent { .. } => ("remote_connect_invalid_intent", Class::InvalidInput),
            Self::InputTooLarge => ("remote_connect_input_too_large", Class::InvalidInput),
            Self::UnsupportedHost => ("remote_connect_unsupported_host", Class::Refused),
            Self::AppArmorProfileUnavailable { .. } => {
                ("remote_connect_apparmor_profile_unavailable", Class::Refused)
            }
            Self::ResourceDirectoryUnavailable { .. } => {
                ("remote_connect_resource_directory_unavailable", Class::Refused)
            }
            Self::ResourceStagingFailed { source, .. } => source.typed_code_class(),
            Self::ConsentMissing => ("remote_connect_consent_missing", Class::Refused),
            Self::ConsentArtifactUnapproved => {
                ("remote_connect_consent_artifact_unapproved", Class::Refused)
            }
            Self::ConsentUnreadable => ("remote_connect_consent_unreadable", Class::Unavailable),
            Self::ResourceBundleUnavailable => {
                ("remote_connect_resource_bundle_unavailable", Class::Unavailable)
            }
            Self::ResourceBundleFailedVerification => {
                ("remote_connect_resource_bundle_failed_verification", Class::Refused)
            }
            Self::InvalidSshPort { .. } => ("remote_connect_invalid_ssh_port", Class::InvalidInput),
            Self::Artifact(_) => ("remote_connect_artifact_rejected", Class::Refused),
            Self::Preparation(_) => ("remote_connect_preparation_failed", Class::Transport),
            Self::Tunnel(_) => ("remote_connect_tunnel_failed", Class::Transport),
            Self::Protocol(source) => (source.code(), source.class()),
            Self::VersionMismatch => ("remote_connect_version_mismatch", Class::Conflict),
            Self::InvalidCatalog => ("remote_connect_invalid_catalog", Class::Refused),
            Self::InvalidEvent => ("remote_connect_invalid_event", Class::Refused),
            Self::Io { .. } => ("remote_connect_io_failed", Class::Transport),
            Self::Timeout { .. } => ("remote_connect_timed_out", Class::Transport),
            Self::OutputTooLarge { .. } => ("remote_connect_output_too_large", Class::Refused),
            Self::Exited { .. } => ("remote_connect_process_exited", Class::Transport),
            Self::LauncherExited => ("remote_connect_launcher_exited", Class::Transport),
            Self::HostKeyChanged { .. } => ("remote_connect_host_key_changed", Class::Credential),
            Self::HostKeyUnverified { .. } => {
                ("remote_connect_host_key_unverified", Class::Credential)
            }
            Self::AuthenticationRefused { .. } => {
                ("remote_connect_authentication_refused", Class::Credential)
            }
            Self::HostUnreachable { .. } => ("remote_connect_host_unreachable", Class::Transport),
            Self::SessionFailed { .. } => ("remote_connect_session_failed", Class::Transport),
            Self::Cancelled => ("remote_connect_cancelled", Class::Refused),
            Self::SupervisorStopped => ("remote_connect_supervisor_stopped", Class::Unavailable),
            Self::CleanupRetentionLimitReached => {
                ("remote_connect_cleanup_retention_limit_reached", Class::Unavailable)
            }
            Self::CleanupFailed { primary, .. } => primary.typed_code_class(),
            Self::StagingCleanup { source, .. } | Self::Diagnosed { source, .. } => {
                source.typed_code_class()
            }
        }
    }
}
