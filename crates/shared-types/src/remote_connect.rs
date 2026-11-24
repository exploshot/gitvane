use crate::remote_catalog::{MAX_GRANTED_REPOSITORIES, RepositoryGrants};
use crate::remote_consent::ResourceBundleStatus;
use crate::remote_events::{InvalidationKind, RepositoryInvalidation};
use crate::remote_path::{MAX_SSH_ABSOLUTE_PATH_BYTES, is_valid_ssh_absolute_path};
use crate::remote_protocol::{
    ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, ServerWelcome,
};
use crate::{JobId, RepositoryEndpoint, parse_repository_endpoint};
use serde::{Deserialize, Serialize};
use shared_errors::RemoteConnectError as Error;
use shared_errors::SshDirectoryError;
use specta::Type;

pub const REMOTE_CONNECT_SCHEMA_VERSION: u16 = 1;
pub const REMOTE_CONNECT_FAILURE_SCHEMA_VERSION: u16 = 3;
pub const REMOTE_REPOSITORY_EVENT: &str = "remote-repository-event";
pub const MAX_REMOTE_CONNECT_BYTES: usize = 8192;
pub const HOST_BYTES: usize = 253;
pub const USER_BYTES: usize = 64;
pub const SSH_CONFIG_PORT: u16 = 0;
const PATH_BYTES: usize = MAX_SSH_ABSOLUTE_PATH_BYTES;
const SINGLE_REPOSITORY: usize = 1;
pub const SSH_CONFIG_SCHEMA_VERSION: u16 = 1;
pub const MAX_SSH_CONFIG_HOSTS: usize = 512;
const RESOURCE_STAGING_QUERY_PREFIX: &str = "remote-resource-staging";
pub const RESOURCE_STAGING_FIRST_SEQUENCE: u32 = 1;

pub fn resource_staging_query_key(session_id: &str, incarnation: &str) -> String {
    format!("{RESOURCE_STAGING_QUERY_PREFIX}:{session_id}:{incarnation}")
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRepositoryIntent {
    #[specta(type = String)]
    label: ProtocolText,
    path: String,
}
impl RemoteRepositoryIntent {
    pub fn label(&self) -> &ProtocolText {
        &self.label
    }
    pub fn path(&self) -> &str {
        &self.path
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRepositoryIntent {
    label: ProtocolText,
    path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireConnectIntent")]
pub struct RemoteConnectIntent {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    repository: RemoteRepositoryIntent,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireConnectIntent {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    repository: WireRepositoryIntent,
}
impl TryFrom<WireConnectIntent> for RemoteConnectIntent {
    type Error = Error;
    fn try_from(wire: WireConnectIntent) -> Result<Self> {
        if wire.schema_version != REMOTE_CONNECT_SCHEMA_VERSION {
            return Err(invalid("schemaVersion"));
        }
        if !valid_ssh_host(&wire.host) {
            return Err(invalid("host"));
        }
        if wire.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
            return Err(invalid("user"));
        }
        if !is_valid_ssh_absolute_path(&wire.repository.path) {
            return Err(invalid("repository.path"));
        }
        Ok(Self {
            schema_version: wire.schema_version,
            host: wire.host,
            user: wire.user,
            port: wire.port,
            repository: RemoteRepositoryIntent {
                label: wire.repository.label,
                path: wire.repository.path,
            },
        })
    }
}
impl RemoteConnectIntent {
    pub fn new(
        host: String,
        user: Option<String>,
        port: u16,
        label: ProtocolText,
        path: String,
    ) -> Result<Self> {
        Self::try_from(WireConnectIntent {
            schema_version: REMOTE_CONNECT_SCHEMA_VERSION,
            host,
            user,
            port,
            repository: WireRepositoryIntent { label, path },
        })
    }
    pub fn with_destination(&self, host: String, user: String, port: u16) -> Result<Self> {
        if !valid_ssh_host(&host) {
            return Err(invalid("host"));
        }
        if !ssh_label(&user, USER_BYTES) {
            return Err(invalid("user"));
        }
        if port == SSH_CONFIG_PORT {
            return Err(invalid("port"));
        }
        let mut resolved = self.clone();
        resolved.host = host;
        resolved.user = Some(user);
        resolved.port = port;
        Ok(resolved)
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn repository(&self) -> &RemoteRepositoryIntent {
        &self.repository
    }
}
pub fn decode_remote_connect_intent(bytes: &[u8]) -> Result<RemoteConnectIntent> {
    if bytes.len() > MAX_REMOTE_CONNECT_BYTES {
        return Err(Error::InputTooLarge);
    }
    let wire: WireConnectIntent = serde_json::from_slice(bytes).map_err(|_| invalid("message"))?;
    RemoteConnectIntent::try_from(wire)
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRepositoryBinding {
    endpoint: String,
    #[specta(type = String)]
    grant_id: RemoteGrantId,
    #[specta(type = String)]
    label: ProtocolText,
    repository_path: String,
}
impl RemoteRepositoryBinding {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn grant_id(&self) -> &RemoteGrantId {
        &self.grant_id
    }
    pub fn label(&self) -> &ProtocolText {
        &self.label
    }
    pub fn repository_path(&self) -> &str {
        &self.repository_path
    }
}
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectionCatalog {
    schema_version: u16,
    #[specta(type = String)]
    session_id: RemoteSessionId,
    #[specta(type = String)]
    incarnation: RemoteIncarnationId,
    #[specta(type = String)]
    daemon_version: ProtocolText,
    repositories: Vec<RemoteRepositoryBinding>,
    resource_bundle_status: ResourceBundleStatus,
    resource_staging_job: JobId,
}
fn endpoint_key(session_id: &RemoteSessionId, incarnation: &RemoteIncarnationId) -> String {
    format!("{}-{}-{}", session_id.as_str().len(), session_id.as_str(), incarnation.as_str())
}
impl RemoteConnectionCatalog {
    pub fn from_authenticated(
        welcome: &ServerWelcome,
        catalog: &RepositoryGrants,
        expected_version: &ProtocolText,
    ) -> Result<Self> {
        catalog.validate()?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || welcome.session_id != catalog.session_id
            || welcome.incarnation != catalog.incarnation
            || catalog.repositories.len() != SINGLE_REPOSITORY
        {
            return Err(Error::InvalidCatalog);
        }
        if &welcome.daemon_version != expected_version {
            return Err(Error::VersionMismatch);
        }
        let key = endpoint_key(&catalog.session_id, &catalog.incarnation);
        let mut repositories = Vec::with_capacity(catalog.repositories.len());
        for repository in &catalog.repositories {
            let endpoint = format!("remote://{key}/{}", repository.grant_id.as_str());
            match parse_repository_endpoint(&endpoint)? {
                RepositoryEndpoint::Remote { host, port: None, path }
                    if host == key && path == format!("/{}", repository.grant_id.as_str()) => {}
                _ => return Err(Error::InvalidCatalog),
            }
            repositories.push(RemoteRepositoryBinding {
                endpoint,
                grant_id: repository.grant_id.clone(),
                label: repository.label.clone(),
                repository_path: repository.repository_path.clone(),
            });
        }
        let resource_staging_job = JobId {
            query_key: resource_staging_query_key(
                catalog.session_id.as_str(),
                catalog.incarnation.as_str(),
            ),
            sequence: RESOURCE_STAGING_FIRST_SEQUENCE,
        };
        Ok(Self {
            schema_version: REMOTE_CONNECT_SCHEMA_VERSION,
            session_id: catalog.session_id.clone(),
            incarnation: catalog.incarnation.clone(),
            daemon_version: welcome.daemon_version.clone(),
            repositories,
            resource_bundle_status: ResourceBundleStatus::Unknown,
            resource_staging_job,
        })
    }
    pub fn add_repository(
        &mut self,
        grant_id: RemoteGrantId,
        label: ProtocolText,
        repository_path: String,
    ) -> Result<String> {
        if self.repositories.len() >= MAX_GRANTED_REPOSITORIES
            || !is_valid_ssh_absolute_path(&repository_path)
            || self
                .repositories
                .iter()
                .any(|known| known.grant_id == grant_id || known.label == label)
        {
            return Err(Error::InvalidCatalog);
        }
        let key = endpoint_key(&self.session_id, &self.incarnation);
        let endpoint = format!("remote://{key}/{}", grant_id.as_str());
        match parse_repository_endpoint(&endpoint)? {
            RepositoryEndpoint::Remote { host, port: None, path }
                if host == key && path == format!("/{}", grant_id.as_str()) => {}
            _ => return Err(Error::InvalidCatalog),
        }
        self.repositories.push(RemoteRepositoryBinding {
            endpoint: endpoint.clone(),
            grant_id,
            label,
            repository_path,
        });
        Ok(endpoint)
    }
    pub fn with_resource_bundle_status(mut self, status: ResourceBundleStatus) -> Self {
        self.resource_bundle_status = status;
        self
    }
    pub fn resource_bundle_status(&self) -> ResourceBundleStatus {
        self.resource_bundle_status
    }
    pub fn resource_staging_job(&self) -> &JobId {
        &self.resource_staging_job
    }
    pub fn session_id(&self) -> &RemoteSessionId {
        &self.session_id
    }
    pub fn incarnation(&self) -> &RemoteIncarnationId {
        &self.incarnation
    }
    pub fn daemon_version(&self) -> &str {
        self.daemon_version.as_str()
    }
    pub fn repositories(&self) -> &[RemoteRepositoryBinding] {
        &self.repositories
    }
    pub fn invalidation(&self, event: &RepositoryInvalidation) -> Result<RemoteRepositoryEvent> {
        event.validate()?;
        if event.session_id != self.session_id || event.incarnation != self.incarnation {
            return Err(Error::InvalidEvent);
        }
        let repository = self
            .repositories
            .iter()
            .find(|repository| repository.grant_id == event.grant_id)
            .ok_or(Error::InvalidEvent)?;
        Ok(self.event(
            repository,
            RemoteRepositoryEventKind::Invalidated {
                epoch: event.epoch,
                sequence: event.sequence,
                generation: event.generation,
                kind: event.kind.clone(),
            },
        ))
    }
    pub fn staging_job_registered(&self, job: JobId) -> Result<RemoteRepositoryEvent> {
        let repository = self.repositories.first().ok_or(Error::InvalidCatalog)?;
        Ok(self.event(repository, RemoteRepositoryEventKind::StagingJobRegistered { job }))
    }
    pub fn disconnected(
        &self,
        reason: RemoteDisconnectReason,
        cause: Option<RemoteLossCause>,
    ) -> Vec<RemoteRepositoryEvent> {
        self.repositories
            .iter()
            .map(|repository| {
                self.event(
                    repository,
                    RemoteRepositoryEventKind::Disconnected { reason, cause: cause.clone() },
                )
            })
            .collect()
    }
    fn event(
        &self,
        repository: &RemoteRepositoryBinding,
        event: RemoteRepositoryEventKind,
    ) -> RemoteRepositoryEvent {
        RemoteRepositoryEvent {
            schema_version: REMOTE_CONNECT_SCHEMA_VERSION,
            endpoint: repository.endpoint.clone(),
            session_id: self.session_id.clone(),
            incarnation: self.incarnation.clone(),
            event,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteDisconnectReason {
    Requested,
    TransportLost,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteLossSide {
    TunnelSsh,
    LauncherSsh,
    Daemon,
    WebSocket,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteLossLimit {
    PongTimeout,
    InvalidationSize,
    FrameSize,
    QueueOverflow,
    PeerClosed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLossTail {
    pub text: String,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLossCause {
    pub side: RemoteLossSide,
    pub limit: Option<RemoteLossLimit>,
    pub exit_code: Option<i32>,
    pub tunnel_stderr: Option<RemoteLossTail>,
    pub launcher_stderr: Option<RemoteLossTail>,
}
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RemoteRepositoryEventKind {
    Reconnecting,
    Reconnected {
        catalog: RemoteConnectionCatalog,
    },
    Invalidated {
        #[specta(type = String)]
        epoch: RequestId,
        #[specta(type = String)]
        sequence: RequestId,
        #[specta(type = String)]
        generation: RequestId,
        kind: InvalidationKind,
    },
    StagingJobRegistered {
        job: JobId,
    },
    Disconnected {
        reason: RemoteDisconnectReason,
        cause: Option<RemoteLossCause>,
    },
}
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRepositoryEvent {
    schema_version: u16,
    endpoint: String,
    #[specta(type = String)]
    session_id: RemoteSessionId,
    #[specta(type = String)]
    incarnation: RemoteIncarnationId,
    event: RemoteRepositoryEventKind,
}
impl RemoteRepositoryEvent {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn event(&self) -> &RemoteRepositoryEventKind {
        &self.event
    }
    pub fn session_id(&self) -> &RemoteSessionId {
        &self.session_id
    }
    pub fn incarnation(&self) -> &RemoteIncarnationId {
        &self.incarnation
    }
    pub fn reconnecting(mut self) -> Self {
        self.event = RemoteRepositoryEventKind::Reconnecting;
        self
    }
    pub fn reconnected(mut self, catalog: RemoteConnectionCatalog) -> Self {
        self.event = RemoteRepositoryEventKind::Reconnected { catalog };
        self
    }
}
pub fn ssh_label(value: &str, maximum: usize) -> bool {
    !value.is_empty()
        && value.len() <= maximum
        && !value.starts_with('-')
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}
pub fn valid_ssh_host(value: &str) -> bool {
    ssh_label(value, HOST_BYTES)
        || (value.len() <= HOST_BYTES && value.parse::<std::net::Ipv6Addr>().is_ok())
}
fn invalid(field: &'static str) -> Error {
    Error::InvalidIntent { field }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteConnectFailureCode {
    InvalidIntent,
    InputTooLarge,
    UnsupportedHost,
    AppArmorProfileUnavailable,
    ResourceDirectoryUnavailable,
    ConsentMissing,
    ConsentArtifactUnapproved,
    ConsentUnreadable,
    InvalidSshPort,
    ArtifactRejected,
    ArtifactUnavailable,
    ArtifactIncompatible,
    ResourceBundleUnavailable,
    ResourceBundleFailedVerification,
    PreparationFailed,
    TunnelFailed,
    ProtocolFailed,
    ProtocolVersionMismatch,
    VersionMismatch,
    InvalidCatalog,
    InvalidEvent,
    IoFailed,
    TimedOut,
    OutputTooLarge,
    ProcessExited,
    HostKeyChanged,
    HostKeyUnverified,
    AuthenticationRefused,
    HostUnreachable,
    Cancelled,
    SupervisorStopped,
    CleanupRetentionLimitReached,
    CleanupFailed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteConnectFailurePhase {
    Capability,
    Upload,
    Preparation,
    Launch,
    Tunnel,
    Authentication,
    Catalog,
    Shutdown,
}
impl From<shared_errors::RemoteConnectPhase> for RemoteConnectFailurePhase {
    fn from(value: shared_errors::RemoteConnectPhase) -> Self {
        use shared_errors::RemoteConnectPhase as Phase;
        match value {
            Phase::Capability => Self::Capability,
            Phase::Upload => Self::Upload,
            Phase::Preparation => Self::Preparation,
            Phase::Launch => Self::Launch,
            Phase::Tunnel => Self::Tunnel,
            Phase::Authentication => Self::Authentication,
            Phase::Catalog => Self::Catalog,
            Phase::Shutdown => Self::Shutdown,
        }
    }
}
const MILLIS_PER_SECOND: u64 = 1000;
pub fn duration_ms(value: std::time::Duration) -> u64 {
    value
        .as_secs()
        .saturating_mul(MILLIS_PER_SECOND)
        .saturating_add(u64::from(value.subsec_millis()))
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectFailure {
    schema_version: u16,
    code: RemoteConnectFailureCode,
    phase: Option<RemoteConnectFailurePhase>,
    exit_code: Option<i32>,
    cleanup_code: Option<RemoteConnectFailureCode>,
    staging_path: Option<String>,
    host: Option<String>,
    elapsed_ms: Option<u64>,
    budget_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    server_version: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    client_version: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    artifact_target: Option<String>,
}
impl RemoteConnectFailure {
    pub fn from_error(error: &Error) -> Self {
        use RemoteConnectFailureCode as Code;
        use RemoteConnectFailurePhase as Phase;
        let (code, phase) = match error {
            Error::InvalidIntent { .. } => (Code::InvalidIntent, None),
            Error::InputTooLarge => (Code::InputTooLarge, None),
            Error::UnsupportedHost => (Code::UnsupportedHost, Some(Phase::Capability)),
            Error::AppArmorProfileUnavailable { .. } => {
                (Code::AppArmorProfileUnavailable, Some(Phase::Launch))
            }
            Error::ResourceDirectoryUnavailable { .. } => {
                (Code::ResourceDirectoryUnavailable, Some(Phase::Launch))
            }
            Error::ConsentMissing => (Code::ConsentMissing, None),
            Error::ConsentArtifactUnapproved => (Code::ConsentArtifactUnapproved, None),
            Error::ConsentUnreadable => (Code::ConsentUnreadable, None),
            Error::ResourceBundleUnavailable => {
                (Code::ResourceBundleUnavailable, Some(Phase::Upload))
            }
            Error::ResourceBundleFailedVerification => {
                (Code::ResourceBundleFailedVerification, Some(Phase::Upload))
            }
            Error::InvalidSshPort { .. } => (Code::InvalidSshPort, Some(Phase::Capability)),
            Error::Artifact(_) => (Code::ArtifactRejected, None),
            Error::Preparation(_) => (Code::PreparationFailed, Some(Phase::Preparation)),
            Error::Tunnel(shared_errors::SshTunnelError::StartTimeout) => {
                (Code::TimedOut, Some(Phase::Tunnel))
            }
            Error::Tunnel(_) => (Code::TunnelFailed, Some(Phase::Tunnel)),
            // see NGG-269
            Error::Protocol(
                shared_errors::Error::RemoteDaemonArtifactUnavailable { .. }
                | shared_errors::Error::RemoteDaemonArtifactMissing { .. },
            ) => (Code::ArtifactUnavailable, None),
            // see NGG-2210
            Error::Protocol(shared_errors::Error::RemoteDaemonArtifactIncompatible { .. }) => {
                (Code::ArtifactIncompatible, None)
            }
            Error::Protocol(shared_errors::Error::RemoteProtocolVersionMismatch { .. }) => {
                (Code::ProtocolVersionMismatch, None)
            }
            Error::Protocol(_) => (Code::ProtocolFailed, None),
            Error::VersionMismatch => (Code::VersionMismatch, Some(Phase::Catalog)),
            Error::InvalidCatalog => (Code::InvalidCatalog, Some(Phase::Catalog)),
            Error::InvalidEvent => (Code::InvalidEvent, None),
            Error::Io { phase, .. } => (Code::IoFailed, Some((*phase).into())),
            Error::Timeout { phase, .. } => (Code::TimedOut, Some((*phase).into())),
            Error::OutputTooLarge { phase } => (Code::OutputTooLarge, Some((*phase).into())),
            Error::Exited { phase, .. } => (Code::ProcessExited, Some((*phase).into())),
            Error::LauncherExited => (Code::ProcessExited, Some(Phase::Launch)),
            Error::HostKeyChanged { phase } => (Code::HostKeyChanged, Some((*phase).into())),
            Error::HostKeyUnverified { phase } => (Code::HostKeyUnverified, Some((*phase).into())),
            Error::AuthenticationRefused { phase } => {
                (Code::AuthenticationRefused, Some((*phase).into()))
            }
            Error::HostUnreachable { phase } => (Code::HostUnreachable, Some((*phase).into())),
            Error::Cancelled => (Code::Cancelled, None),
            Error::SupervisorStopped => (Code::SupervisorStopped, None),
            Error::CleanupRetentionLimitReached => (Code::CleanupRetentionLimitReached, None),
            Error::CleanupFailed { primary, cleanup } => {
                let mut failure = Self::from_error(primary);
                let secondary = Self::from_error(cleanup);
                failure.cleanup_code = Some(secondary.code);
                failure.staging_path = secondary.staging_path.or(failure.staging_path);
                return failure;
            }
            Error::ResourceStagingFailed { phase, source, .. } => {
                let mut failure = Self::from_error(source);
                failure.phase = Some((*phase).into());
                return failure;
            }
            Error::StagingCleanup { path, source } => {
                let mut failure = Self::from_error(source);
                failure.staging_path = Some(path.clone());
                return failure;
            }
            Error::Diagnosed { diagnostics, source } => {
                let mut failure = Self::from_error(source);
                failure.host = Some(diagnostics.host.clone());
                failure.elapsed_ms = Some(duration_ms(diagnostics.elapsed));
                failure.budget_ms = diagnostics.budget.map(duration_ms);
                return failure;
            }
        };
        let exit_code = match error {
            Error::Exited { code, .. } => *code,
            _ => None,
        };
        let (server_version, client_version) = match error {
            Error::Protocol(shared_errors::Error::RemoteProtocolVersionMismatch {
                server_version,
                client_version,
            }) => (Some(*server_version), Some(*client_version)),
            Error::Protocol(shared_errors::Error::RemoteDaemonArtifactIncompatible {
                protocol_mismatch: Some(mismatch),
                ..
            }) => (Some(mismatch.found), Some(mismatch.expected)),
            _ => (None, None),
        };
        let artifact_target = match error {
            Error::Protocol(shared_errors::Error::RemoteDaemonArtifactIncompatible {
                target,
                ..
            }) => Some(target.clone()),
            _ => None,
        };
        Self {
            schema_version: REMOTE_CONNECT_FAILURE_SCHEMA_VERSION,
            code,
            phase,
            exit_code,
            cleanup_code: None,
            staging_path: None,
            host: None,
            elapsed_ms: None,
            budget_ms: None,
            server_version,
            client_version,
            artifact_target,
        }
    }
    pub fn code(&self) -> RemoteConnectFailureCode {
        self.code
    }
    pub fn phase(&self) -> Option<RemoteConnectFailurePhase> {
        self.phase
    }
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }
    pub fn cleanup_code(&self) -> Option<RemoteConnectFailureCode> {
        self.cleanup_code
    }
    pub fn staging_path(&self) -> Option<&str> {
        self.staging_path.as_deref()
    }
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }
    pub fn elapsed_ms(&self) -> Option<u64> {
        self.elapsed_ms
    }
    pub fn budget_ms(&self) -> Option<u64> {
        self.budget_ms
    }
    pub fn server_version(&self) -> Option<u16> {
        self.server_version
    }
    pub fn client_version(&self) -> Option<u16> {
        self.client_version
    }
    pub fn artifact_target(&self) -> Option<&str> {
        self.artifact_target.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}
impl SshConfigHost {
    pub fn is_valid(
        alias: &str,
        hostname: Option<&str>,
        user: Option<&str>,
        port: Option<u16>,
    ) -> bool {
        !alias.is_empty()
            && alias.len() <= HOST_BYTES
            && alias.bytes().all(|byte| !byte.is_ascii_control())
            && hostname.is_none_or(valid_ssh_host)
            && user.is_none_or(|value| ssh_label(value, USER_BYTES))
            && port != Some(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigHosts {
    pub schema_version: u16,
    pub hosts: Vec<SshConfigHost>,
}
impl SshConfigHosts {
    pub fn new(hosts: Vec<SshConfigHost>) -> Self {
        Self { schema_version: SSH_CONFIG_SCHEMA_VERSION, hosts }
    }
}

pub const REMOTE_DIRECTORY_SCHEMA_VERSION: u16 = 1;
pub const MAX_REMOTE_DIRECTORY_ENTRIES: usize = 4096;
pub const MAX_REMOTE_ENTRY_NAME_BYTES: usize = 255;
pub const MAX_REMOTE_DIRECTORY_PATH_BYTES: usize = PATH_BYTES;
pub const REMOTE_HOME_ALIAS: &str = "~";
pub const REMOTE_HOME_PREFIX: &str = "~/";
const ROOT_DIRECTORY: &str = "/";
const PATH_SEPARATOR: char = '/';
const CURRENT_COMPONENT: &str = ".";
const PARENT_COMPONENT: &str = "..";
pub(crate) const BIDIRECTIONAL_CONTROLS: [char; 12] = [
    '\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}',
    '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
];

type DirectoryResult<T> = std::result::Result<T, SshDirectoryError>;

pub(crate) fn has_forgeable_character(value: &str) -> bool {
    value
        .chars()
        .any(|character| character.is_control() || BIDIRECTIONAL_CONTROLS.contains(&character))
}

fn has_traversable_component(body: &str) -> bool {
    body.is_empty()
        || body
            .split(PATH_SEPARATOR)
            .any(|part| part.is_empty() || part == CURRENT_COMPONENT || part == PARENT_COMPONENT)
}

pub fn is_browsable_remote_path(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_REMOTE_DIRECTORY_PATH_BYTES
        || has_forgeable_character(value)
    {
        return false;
    }
    if value == REMOTE_HOME_ALIAS || value == ROOT_DIRECTORY {
        return true;
    }
    match value.strip_prefix(REMOTE_HOME_PREFIX) {
        Some(body) => !has_traversable_component(body),
        None => match value.strip_prefix(ROOT_DIRECTORY) {
            Some(body) => !has_traversable_component(body),
            None => false,
        },
    }
}

pub fn is_absolute_remote_path(value: &str) -> bool {
    value.starts_with(ROOT_DIRECTORY) && is_browsable_remote_path(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteEntryKind {
    Directory,
    File,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDirectoryEntry {
    pub name: String,
    pub kind: RemoteEntryKind,
    pub is_git_repository: bool,
}
impl RemoteDirectoryEntry {
    pub fn is_valid_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= MAX_REMOTE_ENTRY_NAME_BYTES
            && name != CURRENT_COMPONENT
            && name != PARENT_COMPONENT
            && !name.contains(PATH_SEPARATOR)
            && !has_forgeable_character(name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDirectoryListing {
    pub schema_version: u16,
    pub path: String,
    pub entries: Vec<RemoteDirectoryEntry>,
    pub truncated: bool,
    pub omitted_entries: usize,
}
impl RemoteDirectoryListing {
    pub fn new(
        path: String,
        entries: Vec<RemoteDirectoryEntry>,
        truncated: bool,
        omitted_entries: usize,
    ) -> DirectoryResult<Self> {
        if !is_absolute_remote_path(&path)
            || entries.len() > MAX_REMOTE_DIRECTORY_ENTRIES
            || entries.iter().any(|entry| !RemoteDirectoryEntry::is_valid_name(&entry.name))
        {
            return Err(SshDirectoryError::MalformedOutput);
        }
        Ok(Self {
            schema_version: REMOTE_DIRECTORY_SCHEMA_VERSION,
            path,
            entries,
            truncated,
            omitted_entries,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireDirectoryRequest")]
pub struct RemoteDirectoryRequest {
    schema_version: u16,
    pub host: String,
    pub user: Option<String>,
    port: u16,
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireDirectoryRequest {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    path: String,
}
impl TryFrom<WireDirectoryRequest> for RemoteDirectoryRequest {
    type Error = SshDirectoryError;
    fn try_from(wire: WireDirectoryRequest) -> DirectoryResult<Self> {
        if wire.schema_version != REMOTE_DIRECTORY_SCHEMA_VERSION {
            return Err(invalid_request("schemaVersion"));
        }
        if !ssh_label(&wire.host, HOST_BYTES) {
            return Err(invalid_request("host"));
        }
        if wire.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
            return Err(invalid_request("user"));
        }
        if !is_browsable_remote_path(&wire.path) {
            return Err(invalid_request("path"));
        }
        Ok(Self {
            schema_version: wire.schema_version,
            host: wire.host,
            user: wire.user,
            port: wire.port,
            path: wire.path,
        })
    }
}
impl RemoteDirectoryRequest {
    pub fn new(
        host: String,
        user: Option<String>,
        port: u16,
        path: String,
    ) -> DirectoryResult<Self> {
        Self::try_from(WireDirectoryRequest {
            schema_version: REMOTE_DIRECTORY_SCHEMA_VERSION,
            host,
            user,
            port,
            path,
        })
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn path(&self) -> &str {
        &self.path
    }
}

fn invalid_request(field: &'static str) -> SshDirectoryError {
    SshDirectoryError::InvalidRequest { field }
}
