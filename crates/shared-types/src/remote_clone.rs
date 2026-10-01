use crate::remote_connect::{HOST_BYTES, USER_BYTES, is_absolute_remote_path, ssh_label};
use crate::remote_protocol::{
    JsonRpcVersion, MAX_IDENTIFIER_BYTES, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteCloneJobId,
    RemoteIncarnationId, RemoteSessionId, RequestId,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, RemoteCloneRefusal, Result};
use specta::Type;
use std::collections::{BTreeMap, VecDeque};

pub const REMOTE_CLONE_SCHEMA_VERSION: u16 = 1;
pub const MAX_CLONE_URL_BYTES: usize = 2048;
pub const MAX_CLONE_DESTINATION_BYTES: usize = 4096;
// A terminal frame embeds session/incarnation/job identifiers, a 64-char
// head oid and the destination itself; see NGG-285 (B2).
const CLONE_PROGRESS_FRAME_IDENTIFIER_COUNT: usize = 3;
const CLONE_PROGRESS_FRAME_JSON_SCAFFOLD_BYTES: usize = 512;
// A JSON string escapes '"' and '\' as two-byte sequences; the destination
// is otherwise unrestricted, so budget for every byte escaping; NGG-285 (F4).
const CLONE_DESTINATION_JSON_ESCAPE_FACTOR: usize = 2;
pub const MAX_CLONE_PROGRESS_BYTES: usize = MAX_CLONE_DESTINATION_BYTES
    * CLONE_DESTINATION_JSON_ESCAPE_FACTOR
    + CLONE_PROGRESS_FRAME_IDENTIFIER_COUNT * MAX_IDENTIFIER_BYTES
    + HEX_OID_LENGTHS[1]
    + CLONE_PROGRESS_FRAME_JSON_SCAFFOLD_BYTES;
pub const MAX_ACTIVE_CLONE_JOBS_PER_SESSION: usize = 2;
// Bounds replay-protection state for retired jobs; see NGG-285 (B1).
pub const MAX_RETIRED_CLONE_JOB_IDS: usize = 64;
pub const REMOTE_CLONE_PROGRESS_EVENT: &str = "remote-clone-progress-event";
pub const LOCAL_CLONE_PROGRESS_EVENT: &str = "local-clone-progress-event";

const SSH_SCHEME: &str = "ssh://";
const HTTPS_SCHEME: &str = "https://";
const FILE_SCHEME: &str = "file://";
const BARE_PATH_PREFIX: &str = "";
const NETWORK_SCHEMES: [(CloneTransport, &str); 2] =
    [(CloneTransport::Ssh, SSH_SCHEME), (CloneTransport::Https, HTTPS_SCHEME)];
const SCHEME_SEPARATOR: &str = "://";
const AUTHORITY_PREFIX: &str = "//";
const ROOT_PATH: &str = "/";
const PARENT_SEGMENT: &str = "..";
const PATH_SEPARATOR: char = '/';
const USERINFO_SEPARATOR: char = '@';
const PORT_SEPARATOR: char = ':';
const OPTION_PREFIX: char = '-';
const MINIMUM_PORT: u16 = 1;
const FIRST_SEQUENCE: u64 = 1;
const HEX_OID_LENGTHS: [usize; 2] = [40, 64];
const SHELL_METACHARACTERS: [char; 19] = [
    '`', '$', ';', '&', '|', '<', '>', '(', ')', '{', '}', '[', ']', '!', '*', '?', '~', '\'', '"',
];
const PATH_ESCAPE: char = '\\';

fn refusal(reason: RemoteCloneRefusal) -> Error {
    Error::RemoteClone { reason }
}

fn invalid_url() -> Error {
    refusal(RemoteCloneRefusal::InvalidUrl)
}

fn invalid_destination() -> Error {
    refusal(RemoteCloneRefusal::InvalidDestination)
}

fn invalid_frame() -> Error {
    refusal(RemoteCloneRefusal::InvalidFrame)
}

pub fn unknown_clone_job() -> Error {
    refusal(RemoteCloneRefusal::UnknownJob)
}

// see NGG-346: refused when the OS-native confirmation dialog is declined
// or dismissed instead of accepted.
pub fn consent_declined() -> Error {
    refusal(RemoteCloneRefusal::ConsentDeclined)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteCloneFailureCode {
    InvalidSchemaVersion,
    InvalidUrl,
    EmbeddedCredentials,
    UnsupportedTransport,
    InvalidDestination,
    InvalidFrame,
    StaleSequence,
    StageRegressed,
    JobCapacity,
    TerminalAlreadyDelivered,
    UnknownJob,
    ConsentDeclined,
}

impl From<RemoteCloneRefusal> for RemoteCloneFailureCode {
    fn from(value: RemoteCloneRefusal) -> Self {
        match value {
            RemoteCloneRefusal::InvalidSchemaVersion => Self::InvalidSchemaVersion,
            RemoteCloneRefusal::InvalidUrl => Self::InvalidUrl,
            RemoteCloneRefusal::EmbeddedCredentials => Self::EmbeddedCredentials,
            RemoteCloneRefusal::UnsupportedTransport => Self::UnsupportedTransport,
            RemoteCloneRefusal::InvalidDestination => Self::InvalidDestination,
            RemoteCloneRefusal::InvalidFrame => Self::InvalidFrame,
            RemoteCloneRefusal::StaleSequence => Self::StaleSequence,
            RemoteCloneRefusal::StageRegressed => Self::StageRegressed,
            RemoteCloneRefusal::JobCapacity => Self::JobCapacity,
            RemoteCloneRefusal::TerminalAlreadyDelivered => Self::TerminalAlreadyDelivered,
            RemoteCloneRefusal::UnknownJob => Self::UnknownJob,
            RemoteCloneRefusal::ConsentDeclined => Self::ConsentDeclined,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCloneFailure {
    schema_version: u16,
    code: RemoteCloneFailureCode,
}

impl RemoteCloneFailure {
    pub fn from_reason(reason: RemoteCloneRefusal) -> Self {
        Self { schema_version: REMOTE_CLONE_SCHEMA_VERSION, code: reason.into() }
    }
    pub fn code(&self) -> RemoteCloneFailureCode {
        self.code
    }
    pub fn schema_version(&self) -> u16 {
        self.schema_version
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CloneTransport {
    Ssh,
    Https,
    Local,
}

impl CloneTransport {
    // see NGG-857: a local source names a path on the machine running git,
    // so only the local clone flow may run it; remote hosts refuse it.
    pub fn ensure_network(self) -> Result<()> {
        match self {
            Self::Ssh | Self::Https => Ok(()),
            Self::Local => Err(refusal(RemoteCloneRefusal::UnsupportedTransport)),
        }
    }
}

fn strip_scheme<'a>(value: &'a str, scheme: &str) -> Option<&'a str> {
    value
        .get(..scheme.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
        .and_then(|_| value.get(scheme.len()..))
}

fn split_scheme(value: &str) -> Option<(CloneTransport, &'static str, &str)> {
    NETWORK_SCHEMES.iter().find_map(|(transport, scheme)| {
        strip_scheme(value, scheme).map(|rest| (*transport, *scheme, rest))
    })
}

fn local_source(value: &str) -> Option<(&'static str, &str)> {
    match strip_scheme(value, FILE_SCHEME) {
        Some(path) => Some((FILE_SCHEME, path)),
        None if value.starts_with(PATH_SEPARATOR) => Some((BARE_PATH_PREFIX, value)),
        None => None,
    }
}

fn is_absolute_local_path(path: &str) -> bool {
    path.starts_with(PATH_SEPARATOR)
        && !path.starts_with(AUTHORITY_PREFIX)
        && path != ROOT_PATH
        && !path.split(PATH_SEPARATOR).any(|segment| segment == PARENT_SEGMENT)
}

fn is_scp_style(value: &str) -> bool {
    match value.split_once(PORT_SEPARATOR) {
        Some((prefix, suffix)) => {
            !prefix.is_empty()
                && !prefix.contains(PATH_SEPARATOR)
                && !suffix.starts_with(AUTHORITY_PREFIX)
                && !suffix.starts_with(PORT_SEPARATOR)
        }
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CloneUrl {
    text: String,
    transport: CloneTransport,
    host: String,
}

impl CloneUrl {
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn transport(&self) -> CloneTransport {
        self.transport
    }
    pub fn host(&self) -> &str {
        &self.host
    }
}

impl TryFrom<String> for CloneUrl {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if value.is_empty() || value.len() > MAX_CLONE_URL_BYTES {
            return Err(invalid_url());
        }
        if value.starts_with(OPTION_PREFIX) {
            return Err(invalid_url());
        }
        if let Some((scheme, path)) = local_source(&value) {
            if !is_absolute_local_path(path) || path.chars().any(char::is_control) {
                return Err(invalid_url());
            }
            let text = format!("{scheme}{path}");
            return Ok(Self { text, transport: CloneTransport::Local, host: String::new() });
        }
        if value.split_once(PORT_SEPARATOR).is_some_and(|(prefix, suffix)| {
            !prefix.is_empty() && suffix.starts_with(PORT_SEPARATOR)
        }) {
            return Err(refusal(RemoteCloneRefusal::UnsupportedTransport));
        }
        if !value.is_ascii()
            || value.chars().any(|character| {
                character.is_ascii_control()
                    || character.is_ascii_whitespace()
                    || character == PATH_ESCAPE
                    || SHELL_METACHARACTERS.contains(&character)
            })
        {
            return Err(invalid_url());
        }
        let (transport, scheme, rest) = match split_scheme(&value) {
            Some(scheme) => scheme,
            None if is_scp_style(&value) => {
                let (authority, path) = value.split_once(PORT_SEPARATOR).ok_or_else(invalid_url)?;
                let host = match authority.split_once(USERINFO_SEPARATOR) {
                    Some((user, host)) if ssh_label(user, USER_BYTES) => host,
                    Some(_) => return Err(invalid_url()),
                    None => authority,
                };
                if !ssh_label(host, HOST_BYTES)
                    || path.is_empty()
                    || path.split(PATH_SEPARATOR).any(|segment| segment == PARENT_SEGMENT)
                {
                    return Err(invalid_url());
                }
                let host = host.to_owned();
                return Ok(Self { text: value, transport: CloneTransport::Ssh, host });
            }
            None if value.contains(SCHEME_SEPARATOR) => {
                return Err(refusal(RemoteCloneRefusal::UnsupportedTransport));
            }
            None => return Err(invalid_url()),
        };
        let boundary = rest.find(PATH_SEPARATOR).ok_or_else(invalid_url)?;
        let (authority, path) = rest.split_at(boundary);
        if path.is_empty() || !path.starts_with(PATH_SEPARATOR) {
            return Err(invalid_url());
        }
        if path.split(PATH_SEPARATOR).any(|segment| segment == PARENT_SEGMENT) {
            return Err(invalid_url());
        }
        let host_port = match authority.rsplit_once(USERINFO_SEPARATOR) {
            Some((userinfo, host_port)) => {
                if userinfo.contains(PORT_SEPARATOR) {
                    return Err(refusal(RemoteCloneRefusal::EmbeddedCredentials));
                }
                if transport == CloneTransport::Https {
                    return Err(refusal(RemoteCloneRefusal::EmbeddedCredentials));
                }
                if !ssh_label(userinfo, USER_BYTES) {
                    return Err(invalid_url());
                }
                host_port
            }
            None => authority,
        };
        let (host, port) = match host_port.rsplit_once(PORT_SEPARATOR) {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        };
        if !ssh_label(host, HOST_BYTES) {
            return Err(invalid_url());
        }
        if let Some(port) = port {
            if !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid_url());
            }
            let number = port.parse::<u16>().map_err(|_| invalid_url())?;
            if number < MINIMUM_PORT {
                return Err(invalid_url());
            }
        }
        Ok(Self { text: format!("{scheme}{rest}"), transport, host: host.to_owned() })
    }
}

impl From<CloneUrl> for String {
    fn from(value: CloneUrl) -> Self {
        value.text
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CloneDestination(String);

impl CloneDestination {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn parent(&self) -> &str {
        match self.0.rsplit_once(PATH_SEPARATOR) {
            Some(("", _)) | None => ROOT_PATH,
            Some((head, _)) => head,
        }
    }
    pub fn final_segment(&self) -> &str {
        match self.0.rsplit_once(PATH_SEPARATOR) {
            Some((_, tail)) => tail,
            None => &self.0,
        }
    }
}

impl TryFrom<String> for CloneDestination {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if value.len() > MAX_CLONE_DESTINATION_BYTES
            || value == ROOT_PATH
            || !is_absolute_remote_path(&value)
        {
            return Err(invalid_destination());
        }
        match value.rsplit_once(PATH_SEPARATOR) {
            Some((_, tail)) if !tail.is_empty() => Ok(Self(value)),
            _ => Err(invalid_destination()),
        }
    }
}

impl From<CloneDestination> for String {
    fn from(value: CloneDestination) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CloneCredentialMode {
    HostCredentials,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CloneDepthMode {
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireCloneRequest")]
pub struct RemoteCloneRequest {
    schema_version: u16,
    #[specta(type = String)]
    url: CloneUrl,
    #[specta(type = String)]
    destination: CloneDestination,
    credential_mode: CloneCredentialMode,
    depth_mode: CloneDepthMode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireCloneRequest {
    schema_version: u16,
    url: CloneUrl,
    destination: CloneDestination,
    credential_mode: CloneCredentialMode,
    depth_mode: CloneDepthMode,
}

impl TryFrom<WireCloneRequest> for RemoteCloneRequest {
    type Error = Error;

    fn try_from(wire: WireCloneRequest) -> Result<Self> {
        if wire.schema_version != REMOTE_CLONE_SCHEMA_VERSION {
            return Err(refusal(RemoteCloneRefusal::InvalidSchemaVersion));
        }
        Ok(Self {
            schema_version: wire.schema_version,
            url: wire.url,
            destination: wire.destination,
            credential_mode: wire.credential_mode,
            depth_mode: wire.depth_mode,
        })
    }
}

impl RemoteCloneRequest {
    pub fn new(
        url: CloneUrl,
        destination: CloneDestination,
        credential_mode: CloneCredentialMode,
        depth_mode: CloneDepthMode,
    ) -> Result<Self> {
        Self::try_from(WireCloneRequest {
            schema_version: REMOTE_CLONE_SCHEMA_VERSION,
            url,
            destination,
            credential_mode,
            depth_mode,
        })
    }
    pub fn schema_version(&self) -> u16 {
        self.schema_version
    }
    pub fn ensure_network_transport(&self) -> Result<()> {
        self.url.transport().ensure_network()
    }
    pub fn url(&self) -> &CloneUrl {
        &self.url
    }
    pub fn destination(&self) -> &CloneDestination {
        &self.destination
    }
    pub fn credential_mode(&self) -> CloneCredentialMode {
        self.credential_mode
    }
    pub fn depth_mode(&self) -> CloneDepthMode {
        self.depth_mode
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireCloneIntent")]
pub struct RemoteCloneIntent {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    request: RemoteCloneRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireCloneIntent {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    request: WireCloneRequest,
}

impl TryFrom<WireCloneIntent> for RemoteCloneIntent {
    type Error = Error;

    fn try_from(wire: WireCloneIntent) -> Result<Self> {
        if wire.schema_version != REMOTE_CLONE_SCHEMA_VERSION {
            return Err(refusal(RemoteCloneRefusal::InvalidSchemaVersion));
        }
        if !ssh_label(&wire.host, HOST_BYTES) {
            return Err(invalid_destination());
        }
        if wire.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
            return Err(invalid_destination());
        }
        if wire.port == 0 {
            return Err(invalid_destination());
        }
        let request = RemoteCloneRequest::try_from(wire.request)?;
        request.ensure_network_transport()?;
        Ok(Self {
            schema_version: wire.schema_version,
            host: wire.host,
            user: wire.user,
            port: wire.port,
            request,
        })
    }
}

impl RemoteCloneIntent {
    pub fn new(
        host: String,
        user: Option<String>,
        port: u16,
        request: RemoteCloneRequest,
    ) -> Result<Self> {
        Self::try_from(WireCloneIntent {
            schema_version: REMOTE_CLONE_SCHEMA_VERSION,
            host,
            user,
            port,
            request: WireCloneRequest {
                schema_version: request.schema_version,
                url: request.url,
                destination: request.destination,
                credential_mode: request.credential_mode,
                depth_mode: request.depth_mode,
            },
        })
    }
    pub fn schema_version(&self) -> u16 {
        self.schema_version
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
    pub fn request(&self) -> &RemoteCloneRequest {
        &self.request
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloneStartOutcome {
    #[specta(type = String)]
    pub job_id: RemoteCloneJobId,
    #[specta(type = String)]
    pub destination: CloneDestination,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloneCancelOutcome {
    #[specta(type = String)]
    pub job_id: RemoteCloneJobId,
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalCloneProgressEvent {
    #[specta(type = String)]
    pub job_id: RemoteCloneJobId,
    pub update: CloneJobUpdate,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CloneStage {
    Starting,
    Counting,
    Compressing,
    Receiving,
    Resolving,
    CheckingOut,
}

impl CloneStage {
    pub fn rank(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloneProgressUpdate {
    pub stage: CloneStage,
    pub completed_units: u32,
    pub total_units: Option<u32>,
}

impl CloneProgressUpdate {
    pub fn validate(&self) -> Result<()> {
        if self.total_units.is_some_and(|total| self.completed_units > total) {
            return Err(invalid_frame());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CloneFailure {
    DestinationRefused,
    DestinationConflict,
    AuthenticationRejected,
    HostUnreachable,
    GitFailed,
    DaemonRefused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CloneCompletion {
    #[serde(rename_all = "camelCase")]
    Succeeded {
        head_oid: Option<String>,
        #[specta(type = String)]
        destination: CloneDestination,
    },
    Cancelled,
    #[serde(rename_all = "camelCase")]
    Failed {
        failure: CloneFailure,
        #[specta(type = Option<String>)]
        detail: Option<ProtocolText>,
    },
}

impl CloneCompletion {
    pub fn validate(&self) -> Result<()> {
        if let Self::Succeeded { head_oid: Some(oid), .. } = self {
            if !HEX_OID_LENGTHS.contains(&oid.len())
                || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(invalid_frame());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum CloneJobUpdate {
    Progress(CloneProgressUpdate),
    Finished(CloneCompletion),
}

impl CloneJobUpdate {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Progress(update) => update.validate(),
            Self::Finished(completion) => completion.validate(),
        }
    }
    pub fn stage(&self) -> Option<CloneStage> {
        match self {
            Self::Progress(update) => Some(update.stage),
            Self::Finished(_) => None,
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CloneProgressMethod {
    #[serde(rename = "clone.progress")]
    CloneProgress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloneProgressFrame {
    #[specta(type = String)]
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub method: CloneProgressMethod,
    #[specta(type = String)]
    pub session_id: RemoteSessionId,
    #[specta(type = String)]
    pub incarnation: RemoteIncarnationId,
    #[specta(type = String)]
    pub job_id: RemoteCloneJobId,
    #[specta(type = String)]
    pub sequence: RequestId,
    pub update: CloneJobUpdate,
}

impl CloneProgressFrame {
    pub fn validate(&self) -> Result<()> {
        if self.protocol_version != REMOTE_PROTOCOL_VERSION {
            return Err(invalid_frame());
        }
        let encoded = serde_json::to_vec(self).map_err(|_| invalid_frame())?;
        if encoded.len() > MAX_CLONE_PROGRESS_BYTES {
            return Err(invalid_frame());
        }
        self.update.validate()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrackedCloneJob {
    sequence: u64,
    stage_rank: u8,
}

// Live jobs stay in `tracked`; a terminal frame moves the job id into the
// bounded `retired` ring so replay of a stale terminal id is still refused
// without growing state without bound; see NGG-285 (B1).
#[derive(Debug, Default)]
pub struct CloneProgressOrder {
    tracked: BTreeMap<RemoteCloneJobId, TrackedCloneJob>,
    retired: VecDeque<RemoteCloneJobId>,
}

impl CloneProgressOrder {
    pub fn accept(
        &mut self,
        frame: &CloneProgressFrame,
        session: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
    ) -> Result<()> {
        frame.validate()?;
        if &frame.session_id != session || &frame.incarnation != incarnation {
            return Err(invalid_frame());
        }
        let stage_rank = frame.update.stage().map(CloneStage::rank);
        let terminal = frame.update.is_terminal();
        let mut tracked = match self.tracked.get(&frame.job_id) {
            Some(previous) => {
                if previous.sequence.checked_add(1) != Some(frame.sequence.value()) {
                    return Err(refusal(RemoteCloneRefusal::StaleSequence));
                }
                if stage_rank.is_some_and(|rank| rank < previous.stage_rank) {
                    return Err(refusal(RemoteCloneRefusal::StageRegressed));
                }
                *previous
            }
            None => {
                if self.retired.contains(&frame.job_id) {
                    return Err(refusal(RemoteCloneRefusal::TerminalAlreadyDelivered));
                }
                // see NGG-285 (B3)
                if self.tracked.len() >= MAX_ACTIVE_CLONE_JOBS_PER_SESSION {
                    return Err(refusal(RemoteCloneRefusal::JobCapacity));
                }
                if frame.sequence.value() != FIRST_SEQUENCE {
                    return Err(refusal(RemoteCloneRefusal::StaleSequence));
                }
                TrackedCloneJob {
                    sequence: frame.sequence.value(),
                    stage_rank: CloneStage::Starting.rank(),
                }
            }
        };
        tracked.sequence = frame.sequence.value();
        if let Some(rank) = stage_rank {
            tracked.stage_rank = rank;
        }
        if terminal {
            self.tracked.remove(&frame.job_id);
            self.retire(frame.job_id.clone());
        } else {
            self.tracked.insert(frame.job_id.clone(), tracked);
        }
        Ok(())
    }

    fn retire(&mut self, job_id: RemoteCloneJobId) {
        if self.retired.len() >= MAX_RETIRED_CLONE_JOB_IDS {
            self.retired.pop_front();
        }
        self.retired.push_back(job_id);
    }

    pub fn tracked_len(&self) -> usize {
        self.tracked.len() + self.retired.len()
    }
}
