use crate::remote_catalog::RepositoryGrants;
use crate::remote_events::{InvalidationKind, RepositoryInvalidation};
use crate::remote_protocol::{
    ProtocolText, RemoteGrantId, RemoteIncarnationId, RemoteSessionId, RequestId, ServerWelcome,
    REMOTE_PROTOCOL_VERSION,
};
use crate::{parse_repository_endpoint, RepositoryEndpoint};
use serde::{Deserialize, Serialize};
use shared_errors::RemoteConnectError as Error;
use specta::Type;

pub const REMOTE_CONNECT_SCHEMA_VERSION: u16 = 1;
pub const REMOTE_REPOSITORY_EVENT: &str = "remote-repository-event";
pub const MAX_REMOTE_CONNECT_BYTES: usize = 8192;
pub const HOST_BYTES: usize = 253;
pub const USER_BYTES: usize = 64;
const PATH_BYTES: usize = 4096;
const SINGLE_REPOSITORY: usize = 1;
pub const SSH_CONFIG_SCHEMA_VERSION: u16 = 1;
pub const MAX_SSH_CONFIG_HOSTS: usize = 512;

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
        if !ssh_label(&wire.host, HOST_BYTES) {
            return Err(invalid("host"));
        }
        if wire.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
            return Err(invalid("user"));
        }
        if wire.port == 0 {
            return Err(invalid("port"));
        }
        if !safe_path(&wire.repository.path) {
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
        let key = format!(
            "{}-{}-{}",
            catalog.session_id.as_str().len(),
            catalog.session_id.as_str(),
            catalog.incarnation.as_str()
        );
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
            });
        }
        Ok(Self {
            schema_version: REMOTE_CONNECT_SCHEMA_VERSION,
            session_id: catalog.session_id.clone(),
            incarnation: catalog.incarnation.clone(),
            daemon_version: welcome.daemon_version.clone(),
            repositories,
        })
    }
    pub fn session_id(&self) -> &RemoteSessionId {
        &self.session_id
    }
    pub fn incarnation(&self) -> &RemoteIncarnationId {
        &self.incarnation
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
    pub fn disconnected(&self, reason: RemoteDisconnectReason) -> Vec<RemoteRepositoryEvent> {
        self.repositories
            .iter()
            .map(|repository| {
                self.event(repository, RemoteRepositoryEventKind::Disconnected { reason })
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
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RemoteRepositoryEventKind {
    Invalidated {
        #[specta(type = String)]
        epoch: RequestId,
        #[specta(type = String)]
        sequence: RequestId,
        #[specta(type = String)]
        generation: RequestId,
        kind: InvalidationKind,
    },
    Disconnected {
        reason: RemoteDisconnectReason,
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
}
pub fn ssh_label(value: &str, maximum: usize) -> bool {
    !value.is_empty()
        && value.len() <= maximum
        && !value.starts_with('-')
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}
fn safe_path(value: &str) -> bool {
    value.starts_with('/')
        && value.len() > 1
        && value.len() <= PATH_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
        && value[1..].split('/').all(|part| !part.is_empty() && part != "." && part != "..")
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
    ArtifactRejected,
    PreparationFailed,
    TunnelFailed,
    ProtocolFailed,
    VersionMismatch,
    InvalidCatalog,
    InvalidEvent,
    IoFailed,
    TimedOut,
    OutputTooLarge,
    ProcessExited,
    Cancelled,
    SupervisorStopped,
    CleanupFailed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteConnectFailurePhase {
    Capability,
    Upload,
    Preparation,
    Launch,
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
            Phase::Authentication => Self::Authentication,
            Phase::Catalog => Self::Catalog,
            Phase::Shutdown => Self::Shutdown,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteConnectFailure {
    schema_version: u16,
    code: RemoteConnectFailureCode,
    phase: Option<RemoteConnectFailurePhase>,
}
impl RemoteConnectFailure {
    pub fn from_error(error: &Error) -> Self {
        use RemoteConnectFailureCode as Code;
        use RemoteConnectFailurePhase as Phase;
        let (code, phase) = match error {
            Error::InvalidIntent { .. } => (Code::InvalidIntent, None),
            Error::InputTooLarge => (Code::InputTooLarge, None),
            Error::UnsupportedHost => (Code::UnsupportedHost, Some(Phase::Capability)),
            Error::Artifact(_) => (Code::ArtifactRejected, None),
            Error::Preparation(_) => (Code::PreparationFailed, Some(Phase::Preparation)),
            Error::Tunnel(_) => (Code::TunnelFailed, Some(Phase::Launch)),
            Error::Protocol(_) => (Code::ProtocolFailed, None),
            Error::VersionMismatch => (Code::VersionMismatch, Some(Phase::Catalog)),
            Error::InvalidCatalog => (Code::InvalidCatalog, Some(Phase::Catalog)),
            Error::InvalidEvent => (Code::InvalidEvent, None),
            Error::Io { phase, .. } => (Code::IoFailed, Some((*phase).into())),
            Error::Timeout { phase } => (Code::TimedOut, Some((*phase).into())),
            Error::OutputTooLarge { phase } => (Code::OutputTooLarge, Some((*phase).into())),
            Error::Exited { phase, .. } => (Code::ProcessExited, Some((*phase).into())),
            Error::Cancelled => (Code::Cancelled, None),
            Error::SupervisorStopped => (Code::SupervisorStopped, None),
            Error::CleanupFailed { .. } => (Code::CleanupFailed, Some(Phase::Shutdown)),
        };
        Self { schema_version: REMOTE_CONNECT_SCHEMA_VERSION, code, phase }
    }
    pub fn code(&self) -> RemoteConnectFailureCode {
        self.code
    }
    pub fn phase(&self) -> Option<RemoteConnectFailurePhase> {
        self.phase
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
            && hostname.is_none_or(|value| ssh_label(value, HOST_BYTES))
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
