use crate::remote_connect::has_forgeable_character;
use crate::validated_string::validated_string;
use serde::{Deserialize, Serialize};
use shared_errors::{
    Error, ErrorClass, RemoteProtocolRefusal, Result, canonical_error_code, error_class_for_code,
};

pub const REMOTE_PROTOCOL_VERSION: u16 = 75;
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_LFS_STORE_OBJECT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_LFS_STORE_BASE64_BYTES: usize = MAX_LFS_STORE_OBJECT_BYTES.div_ceil(3) * 4;
pub const MAX_CHUNKED_REQUEST_BYTES: usize = 4 * MAX_REQUEST_BYTES;
pub const MAX_CHUNKED_REQUEST_FRAMING_BYTES: usize = 4 * MIN_FRAME_BYTES;
const JSON_ESCAPE_EXPANSION: usize = 6;
pub const MAX_CHUNKED_REQUEST_WIRE_BYTES: usize =
    JSON_ESCAPE_EXPANSION * (MAX_CHUNKED_REQUEST_BYTES + MAX_CHUNKED_REQUEST_FRAMING_BYTES);
pub const REQUEST_CHUNK_CONTINUATION: u8 = 0;
pub const REQUEST_CHUNK_FINAL: u8 = 1;
pub const REQUEST_CHUNK_MARKER_BYTES: usize = 1;
pub const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
pub const MIN_FRAME_BYTES: usize = 1024;
pub const MAX_DETAIL_CHARACTERS: usize = 256;
const EMPTY_DIAGNOSTIC: &str = "Remote operation failed";
const MIN_IDENTIFIER_BYTES: usize = 16;
pub(crate) const MAX_IDENTIFIER_BYTES: usize = 128;
const MAX_REQUEST_ID_DIGITS: usize = 20;
const INVALID_REQUEST_CODE: i32 = -32600;
const METHOD_NOT_FOUND_CODE: i32 = -32601;
const INVALID_PARAMETERS_CODE: i32 = -32602;
const EXECUTION_FAILED_CODE: i32 = -32000;
const UNAUTHORIZED_CODE: i32 = -32001;
const OUTCOME_UNKNOWN_CODE: i32 = -32002;
const WORKTREE_OCCUPIED_CODE: i32 = -32003;
const HOST_CREDENTIAL_UNAVAILABLE_CODE: i32 = -32004;
const REVERT_MAINLINE_REQUIRED_CODE: i32 = -32005;
const REVERT_MAINLINE_INVALID_CODE: i32 = -32006;
const GIT_EXIT_CODE: i32 = -32007;

fn refusal(reason: RemoteProtocolRefusal) -> Error {
    Error::RemoteProtocol { reason }
}

pub fn valid_identifier(value: &str) -> bool {
    (MIN_IDENTIFIER_BYTES..=MAX_IDENTIFIER_BYTES).contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

validated_string!(
    RemoteSessionId,
    valid_identifier,
    refusal(RemoteProtocolRefusal::InvalidIdentifier)
);
validated_string!(
    RemoteIncarnationId,
    valid_identifier,
    refusal(RemoteProtocolRefusal::InvalidIdentifier)
);
validated_string!(
    RemoteGrantId,
    valid_identifier,
    refusal(RemoteProtocolRefusal::InvalidIdentifier)
);
validated_string!(
    HandshakeNonce,
    valid_identifier,
    refusal(RemoteProtocolRefusal::InvalidIdentifier)
);
validated_string!(
    RemoteCloneJobId,
    valid_identifier,
    refusal(RemoteProtocolRefusal::InvalidIdentifier)
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RequestId(u64);

impl RequestId {
    pub fn new(value: u64) -> Result<Self> {
        if value == 0 {
            return Err(refusal(RemoteProtocolRefusal::InvalidIdentifier));
        }
        Ok(Self(value))
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

impl TryFrom<String> for RequestId {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if value.is_empty()
            || value.len() > MAX_REQUEST_ID_DIGITS
            || value.starts_with('0')
            || !value.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(refusal(RemoteProtocolRefusal::InvalidIdentifier));
        }
        let number =
            value.parse().map_err(|_| refusal(RemoteProtocolRefusal::InvalidIdentifier))?;
        Self::new(number)
    }
}

impl From<RequestId> for String {
    fn from(value: RequestId) -> Self {
        value.0.to_string()
    }
}

fn valid_protocol_text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= MAX_DETAIL_CHARACTERS
        && !has_forgeable_character(value)
}

validated_string!(ProtocolText, valid_protocol_text, refusal(RemoteProtocolRefusal::InvalidText));

impl ProtocolText {
    pub fn from_diagnostic(value: &str) -> Result<Self> {
        let bounded: String = value
            .chars()
            .filter(|character| !has_forgeable_character(&character.to_string()))
            .take(MAX_DETAIL_CHARACTERS)
            .collect();
        let diagnostic =
            if bounded.trim().is_empty() { EMPTY_DIAGNOSTIC.to_owned() } else { bounded };
        Self::try_from(diagnostic)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JsonRpcVersion {
    #[serde(rename = "2.0")]
    V2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RpcMethod {
    #[serde(rename = "repository.transport")]
    RepositoryTransport,
    #[serde(rename = "repository.read")]
    RepositoryRead,
    #[serde(rename = "repository.jobProgress")]
    RepositoryJobProgress,
    #[serde(rename = "repository.jobCancel")]
    RepositoryJobCancel,
    #[serde(rename = "repository.mutation")]
    RepositoryMutation,
    #[serde(rename = "repository.lfsStore")]
    RepositoryLfsStore,
    #[serde(rename = "host.clone")]
    HostClone,
    #[serde(rename = "host.liveControl")]
    HostLiveControl,
    #[serde(rename = "repository.leaseControl")]
    RepositoryLeaseControl,
    #[serde(rename = "repository.workerControl")]
    RepositoryWorkerControl,
    #[serde(rename = "repository.agentRun")]
    RepositoryAgentRun,
    #[serde(rename = "repository.conflictDispatch")]
    RepositoryConflictDispatch,
}

// Generic transports register launches by projection, never by output.
pub trait RpcOperation {
    fn method(&self) -> RpcMethod;
    fn expected_response_bytes(&self) -> Option<usize> {
        None
    }
    fn interrupted_outcome_unknown(&self) -> bool {
        true
    }
    fn worker_control(&self) -> Option<&crate::remote_workers::WorkerControlOperation> {
        None
    }
    fn lease_control(&self) -> Option<&crate::remote_leases::LeaseControlOperation> {
        None
    }
    fn worker_control_result<'a>(
        &self,
        _result: &'a dyn std::any::Any,
    ) -> Option<&'a crate::remote_workers::WorkerControlResult> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientHello {
    pub protocol_version: u16,
    pub client_nonce: HandshakeNonce,
    pub client_version: ProtocolText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerWelcome {
    pub protocol_version: u16,
    pub client_nonce: HandshakeNonce,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub daemon_version: ProtocolText,
    pub request_bytes: usize,
    pub response_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerVersionRefusal {
    pub kind: ServerVersionRefusalKind,
    pub server_version: u16,
    pub client_version: u16,
}

pub const SERVER_VERSION_REFUSAL_KIND: &str = "protocolVersionRefusal";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerVersionRefusalKind {
    #[serde(rename = "protocolVersionRefusal")]
    ProtocolVersionRefusal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RpcRequest<P> {
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub id: RequestId,
    pub grant_id: RemoteGrantId,
    pub method: RpcMethod,
    pub params: P,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RpcSuccess<R> {
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub id: RequestId,
    pub grant_id: RemoteGrantId,
    pub result: R,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "i32", into = "i32")]
pub enum RpcFailureCode {
    InvalidRequest,
    MethodNotFound,
    InvalidParameters,
    ExecutionFailed,
    Unauthorized,
    OutcomeUnknown,
    WorktreeOccupiedByAgent,
    HostCredentialUnavailable,
    RevertMainlineRequired,
    RevertMainlineInvalid,
    GitExit,
}

impl From<RpcFailureCode> for i32 {
    fn from(value: RpcFailureCode) -> Self {
        match value {
            RpcFailureCode::InvalidRequest => INVALID_REQUEST_CODE,
            RpcFailureCode::MethodNotFound => METHOD_NOT_FOUND_CODE,
            RpcFailureCode::InvalidParameters => INVALID_PARAMETERS_CODE,
            RpcFailureCode::ExecutionFailed => EXECUTION_FAILED_CODE,
            RpcFailureCode::Unauthorized => UNAUTHORIZED_CODE,
            RpcFailureCode::OutcomeUnknown => OUTCOME_UNKNOWN_CODE,
            RpcFailureCode::WorktreeOccupiedByAgent => WORKTREE_OCCUPIED_CODE,
            RpcFailureCode::HostCredentialUnavailable => HOST_CREDENTIAL_UNAVAILABLE_CODE,
            RpcFailureCode::RevertMainlineRequired => REVERT_MAINLINE_REQUIRED_CODE,
            RpcFailureCode::RevertMainlineInvalid => REVERT_MAINLINE_INVALID_CODE,
            RpcFailureCode::GitExit => GIT_EXIT_CODE,
        }
    }
}

impl TryFrom<i32> for RpcFailureCode {
    type Error = Error;

    fn try_from(value: i32) -> Result<Self> {
        match value {
            INVALID_REQUEST_CODE => Ok(Self::InvalidRequest),
            METHOD_NOT_FOUND_CODE => Ok(Self::MethodNotFound),
            INVALID_PARAMETERS_CODE => Ok(Self::InvalidParameters),
            EXECUTION_FAILED_CODE => Ok(Self::ExecutionFailed),
            UNAUTHORIZED_CODE => Ok(Self::Unauthorized),
            OUTCOME_UNKNOWN_CODE => Ok(Self::OutcomeUnknown),
            WORKTREE_OCCUPIED_CODE => Ok(Self::WorktreeOccupiedByAgent),
            HOST_CREDENTIAL_UNAVAILABLE_CODE => Ok(Self::HostCredentialUnavailable),
            REVERT_MAINLINE_REQUIRED_CODE => Ok(Self::RevertMainlineRequired),
            REVERT_MAINLINE_INVALID_CODE => Ok(Self::RevertMainlineInvalid),
            GIT_EXIT_CODE => Ok(Self::GitExit),
            _ => Err(refusal(RemoteProtocolRefusal::InvalidEnvelope)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RpcFailureWire")]
pub struct RpcFailure {
    pub code: RpcFailureCode,
    pub message: ProtocolText,
    pub data: Option<crate::remote_leases::RemoteOccupiedRefusal>,
    pub git_exit: Option<RemoteGitExit>,
    pub typed: Option<Box<RpcTypedFailure>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteGitExit {
    pub exit_code: u8,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RpcTypedFailureWire", into = "RpcTypedFailureWire")]
pub struct RpcTypedFailure {
    code: String,
    class: String,
    refusal: Option<crate::ipc_refusal::IpcRefusal>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RpcTypedFailureWire {
    code: String,
    class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refusal: Option<crate::ipc_refusal::IpcRefusal>,
}
impl RpcTypedFailure {
    pub fn new(code: &str, class: ErrorClass) -> Result<Self> {
        if error_class_for_code(code) != Some(class) {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        Ok(Self { code: code.to_owned(), class: class.as_str().to_owned(), refusal: None })
    }

    pub fn from_error(error: &Error) -> Result<Self> {
        let mut failure = Self::new(error.code(), error.class())?;
        failure.refusal = crate::ipc_refusal::refusal(error);
        Ok(failure)
    }

    pub fn refusal(&self) -> Option<&crate::ipc_refusal::IpcRefusal> {
        self.refusal.as_ref()
    }

    pub fn code(&self) -> Result<&'static str> {
        canonical_error_code(&self.code)
            .ok_or_else(|| refusal(RemoteProtocolRefusal::InvalidEnvelope))
    }

    pub fn class(&self) -> Result<ErrorClass> {
        error_class_for_code(&self.code)
            .ok_or_else(|| refusal(RemoteProtocolRefusal::InvalidEnvelope))
    }
}
impl TryFrom<RpcTypedFailureWire> for RpcTypedFailure {
    type Error = Error;
    fn try_from(value: RpcTypedFailureWire) -> Result<Self> {
        let class = error_class_for_code(&value.code)
            .ok_or_else(|| refusal(RemoteProtocolRefusal::InvalidEnvelope))?;
        if class.as_str() != value.class {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        if value.refusal.as_ref().is_some_and(|refusal| !refusal.matches_code(&value.code)) {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        let mut failure = Self::new(&value.code, class)?;
        failure.refusal = value.refusal;
        Ok(failure)
    }
}
impl From<RpcTypedFailure> for RpcTypedFailureWire {
    fn from(value: RpcTypedFailure) -> Self {
        Self { code: value.code, class: value.class, refusal: value.refusal }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RpcFailureWire {
    code: RpcFailureCode,
    message: ProtocolText,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<crate::remote_leases::RemoteOccupiedRefusal>,
    #[serde(rename = "gitExit", skip_serializing_if = "Option::is_none")]
    git_exit: Option<RemoteGitExit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    typed: Option<Box<RpcTypedFailure>>,
}
impl TryFrom<RpcFailureWire> for RpcFailure {
    type Error = Error;
    fn try_from(value: RpcFailureWire) -> Result<Self> {
        if (value.code == RpcFailureCode::WorktreeOccupiedByAgent) != value.data.is_some() {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        if (value.code == RpcFailureCode::GitExit) != value.git_exit.is_some()
            || value.git_exit.as_ref().is_some_and(|git_exit| git_exit.exit_code == 0)
        {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        if value.typed.is_some() && value.code != RpcFailureCode::ExecutionFailed {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        Ok(Self {
            code: value.code,
            message: value.message,
            data: value.data,
            git_exit: value.git_exit,
            typed: value.typed,
        })
    }
}
impl Serialize for RpcFailure {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let wire = RpcFailureWire::from(self.clone());
        Self::try_from(wire.clone()).map_err(serde::ser::Error::custom)?;
        wire.serialize(serializer)
    }
}
impl From<RpcFailure> for RpcFailureWire {
    fn from(value: RpcFailure) -> Self {
        Self {
            code: value.code,
            message: value.message,
            data: value.data,
            git_exit: value.git_exit,
            typed: value.typed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RpcErrorResponse {
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub id: RequestId,
    pub grant_id: RemoteGrantId,
    pub error: RpcFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcResponse<R> {
    Success(RpcSuccess<R>),
    Failure(RpcErrorResponse),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CancelMethod {
    #[serde(rename = "request.cancel")]
    RequestCancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelNotification {
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub method: CancelMethod,
    pub request_id: RequestId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ClientMessage<P> {
    Request(RpcRequest<P>),
    Cancel(CancelNotification),
}
