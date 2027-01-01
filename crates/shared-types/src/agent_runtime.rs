use crate::account_registry::AccountId;
use crate::agent_tooling::{valid_tool_oid, valid_tool_text};
use crate::{AgentProposalDraftRef, Worktree};
use serde::de::{Error as DeError, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use shared_errors::{
    AgentRunError, AgentRunOutputInvalidCause, AgentRunRequestField, Error, InvalidRequestSite,
    MicroVmStage, ModelKeyRefusal, Result,
};
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU8, Ordering};

const ID_BYTES: usize = 16;
const ID_HEX_BYTES: usize = ID_BYTES * 2;
const SHA256_HEX_BYTES: usize = 64;
const MAX_RUN_GROUP_ID_BYTES: usize = 128;
const MAX_REPOSITORY_PATH_BYTES: usize = 4096;
const MAX_REPOSITORY_ID_BYTES: usize = 4096;
const MAX_WORKTREE_PATH_BYTES: usize = 4096;
const MAX_TASK_REF_BYTES: usize = 4096;
const MAX_AGENT_DISPLAY_NAME_BYTES: usize = 256;
const MAX_AGENT_PROVIDER_BYTES: usize = 128;
const MAX_CURSOR_BYTES: usize = 4096;
pub const MAX_PAGE_ROWS: usize = 1000;
pub const MAX_AGENT_RUN_TEXT_BYTES: usize = 65_536;
pub const MAX_REPOSITORY_INSTRUCTION_BYTES: usize = 16 * 1024;
pub const MAX_AGENT_CONTEXT_REF_BYTES: usize = 256;
pub const MAX_AGENT_CONTEXT_REFS: usize = 128;
pub const MAX_AGENT_PROPOSAL_DRAFT_REFS: usize = 128;
const HOST_CONTEXT_REF_PREFIX: &str = "host:";
const OID_CONTEXT_REF_PREFIX: &str = "oid:";

fn invalid_request() -> Error {
    Error::invalid_agent_run(InvalidRequestSite::AgentRunDtoValidation)
}

fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

fn validate_origin(
    display_name: &Option<String>,
    provider: &Option<String>,
    ticket_ref: &Option<String>,
) -> Result<()> {
    if display_name.as_deref().is_some_and(|value| !valid_text(value, MAX_AGENT_DISPLAY_NAME_BYTES))
    {
        return Err(Error::invalid_agent_run(InvalidRequestSite::OriginDisplayNameInvalid));
    }
    if provider.as_deref().is_some_and(|value| !valid_text(value, MAX_AGENT_PROVIDER_BYTES)) {
        return Err(Error::invalid_agent_run(InvalidRequestSite::OriginProviderInvalid));
    }
    if ticket_ref.as_deref().is_some_and(|value| !valid_text(value, MAX_TASK_REF_BYTES)) {
        return Err(Error::invalid_agent_run(InvalidRequestSite::OriginTicketRefInvalid));
    }
    Ok(())
}

pub fn validate_repository_id(value: &str) -> Result<()> {
    if !valid_text(value, MAX_REPOSITORY_ID_BYTES) {
        return Err(invalid_request());
    }
    Ok(())
}

fn valid_absolute_path(value: &str, max_bytes: usize) -> bool {
    valid_text(value, max_bytes)
        && std::path::Path::new(value).is_absolute()
        && !value.split('/').any(|component| matches!(component, "." | ".."))
}

pub fn validate_agent_run_repository_path(value: &str) -> Result<()> {
    if !valid_absolute_path(value, MAX_REPOSITORY_PATH_BYTES) {
        return Err(Error::invalid_agent_run(InvalidRequestSite::RepositoryPathInvalid));
    }
    Ok(())
}

fn decode_id(value: &str) -> Result<[u8; ID_BYTES]> {
    if value.len() != ID_HEX_BYTES
        || !value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(invalid_request());
    }
    let mut decoded = [0u8; ID_BYTES];
    for (index, byte) in decoded.iter_mut().enumerate() {
        let pair = value.get(index * 2..index * 2 + 2).ok_or_else(invalid_request)?;
        *byte = u8::from_str_radix(pair, 16).map_err(|_| invalid_request())?;
    }
    Ok(decoded)
}

fn encode_id(bytes: &[u8; ID_BYTES]) -> String {
    let mut encoded = String::with_capacity(ID_HEX_BYTES);
    for byte in bytes {
        encoded.push_str(&format!("{byte:02x}"));
    }
    encoded
}

macro_rules! run_id {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $name([u8; ID_BYTES]);

        impl $name {
            pub fn generate() -> Result<Self> {
                let mut bytes = [0u8; ID_BYTES];
                getrandom::fill(&mut bytes)
                    .map_err(|_| Error::AgentRun { reason: AgentRunError::RandomUnavailable })?;
                Ok(Self(bytes))
            }

            pub fn from_bytes(bytes: [u8; ID_BYTES]) -> Self {
                Self(bytes)
            }

            pub fn bytes(self) -> [u8; ID_BYTES] {
                self.0
            }

            pub fn to_hex(self) -> String {
                encode_id(&self.0)
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;

            fn try_from(value: String) -> Result<Self> {
                Ok(Self(decode_id(&value)?))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.to_hex()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&encode_id(&self.0))
            }
        }
    };
}

run_id!(AgentRunId);
run_id!(WorktreeId);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunAttempt(u64);

impl RunAttempt {
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RunGroupId(String);

impl RunGroupId {
    pub fn new(value: String) -> Result<Self> {
        Self::try_from(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RunGroupId {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if value.is_empty()
            || value.len() > MAX_RUN_GROUP_ID_BYTES
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(invalid_request());
        }
        Ok(Self(value))
    }
}

impl From<RunGroupId> for String {
    fn from(value: RunGroupId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IsolationClass {
    MicroVm,
    Host,
}

const MICRO_VM_LABEL: &str = "microVM";
const HOST_LABEL: &str = "On this computer";

impl fmt::Display for IsolationClass {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MicroVm => MICRO_VM_LABEL,
            Self::Host => HOST_LABEL,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunKind {
    LocalTask,
    Author,
    Reviewer,
    Conflict,
    UserLayerBuild,
    AccountSignIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    Queued,
    WaitingForAccount,
    Preparing,
    Running,
    Idle,
    Pausing,
    Paused,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    RecoveryBlocked,
}

impl RunState {
    pub fn permits(self, step: RunStepKind, next: Self) -> bool {
        use RunState::*;
        use RunStepKind::*;
        if matches!(self, Completed | Failed | Cancelled) {
            return self == next && step == WorktreeCleanup;
        }
        if step == WorktreeCleanup {
            return false;
        }
        match (self, next) {
            (Queued, Queued) => matches!(step, Admission | Reconcile),
            (Preparing, Preparing) => matches!(step, WorktreeCreate | RunnerStart | Reconcile),
            (Running, Running) => {
                matches!(step, Execution | EgressDenied | GuestExit | OutputArtifact | Reconcile)
            }
            (Pausing, Pausing) => matches!(step, Pause | Stop | Reconcile),
            (Paused, Paused) => matches!(step, Pause | Reconcile),
            (Cancelling, Cancelling | Cancelled) => matches!(step, Stop | Reconcile),
            (Idle, Idle)
            | (WaitingForAccount, WaitingForAccount)
            | (RecoveryBlocked, RecoveryBlocked)
            | (Running | WaitingForAccount, Queued)
            | (Running, WaitingForAccount)
            | (Idle, Completed) => step == Reconcile,
            (Queued, Preparing) => step == Admission,
            (RecoveryBlocked, Preparing) => step == WorktreeCreate,
            (Preparing, Running) => step == RunnerStart,
            (Running, Pausing) => step == Pause,
            (Pausing, Paused) => matches!(step, Pause | Stop),
            (Running, Idle | Completed) => step == GuestExit,
            (Idle | Paused | RecoveryBlocked, Queued) => matches!(step, Admission | Reconcile),
            (
                Queued | Preparing | Running | Idle | Pausing | Paused | RecoveryBlocked
                | WaitingForAccount,
                Cancelling,
            )
            | (Queued, Cancelled) => step == Stop,
            (
                Queued | Preparing | Running | Idle | Pausing | Paused | Cancelling
                | RecoveryBlocked | WaitingForAccount,
                Failed,
            )
            | (
                Queued | Preparing | Running | Idle | Pausing | Paused | Cancelling,
                RecoveryBlocked,
            ) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStepKind {
    Admission,
    WorktreeCreate,
    RunnerStart,
    Execution,
    EgressDenied,
    GuestExit,
    OutputArtifact,
    Pause,
    Stop,
    Reconcile,
    WorktreeCleanup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStepState {
    Started,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreeDisposition {
    None,
    Active,
    RetainedDirty,
    RetainedUnknown,
    CleanRemovable,
    Removed,
}

pub const MAX_CLI_EXIT_DIAGNOSTIC_BYTES: usize = 512;
pub const MAX_CLI_STDERR_TAIL_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CliExitDiagnostic(String);

impl CliExitDiagnostic {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CliExitDiagnostic {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if !valid_tool_text(&value, MAX_CLI_EXIT_DIAGNOSTIC_BYTES, false) {
            return Err(invalid_request());
        }
        Ok(Self(value))
    }
}

impl From<CliExitDiagnostic> for String {
    fn from(value: CliExitDiagnostic) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CliStderrTail(String);

impl CliStderrTail {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CliStderrTail {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if !valid_tool_text(&value, MAX_CLI_STDERR_TAIL_BYTES, false) {
            return Err(invalid_request());
        }
        Ok(Self(value))
    }
}

impl From<CliStderrTail> for String {
    fn from(value: CliStderrTail) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RelayEndReason {
    Eof,
    WriteError,
    EofWithoutGuestExit,
}

const RELAY_OPEN: u8 = 0;
const RELAY_EOF: u8 = 1;
const RELAY_WRITE_ERROR: u8 = 2;
const RELAY_EOF_WITHOUT_GUEST_EXIT: u8 = 3;

pub struct RelayExitSignal {
    reason: AtomicU8,
}

impl Default for RelayExitSignal {
    fn default() -> Self {
        Self { reason: AtomicU8::new(RELAY_OPEN) }
    }
}

impl RelayExitSignal {
    pub fn mark_eof(&self) {
        let _ = self.reason.compare_exchange(
            RELAY_OPEN,
            RELAY_EOF,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn mark_write_error(&self) {
        let _ = self.reason.compare_exchange(
            RELAY_OPEN,
            RELAY_WRITE_ERROR,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn mark_guest_exit_missing(&self) {
        let _ = self.reason.compare_exchange(
            RELAY_EOF,
            RELAY_EOF_WITHOUT_GUEST_EXIT,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn reason(&self) -> Option<RelayEndReason> {
        match self.reason.load(Ordering::Acquire) {
            RELAY_EOF => Some(RelayEndReason::Eof),
            RELAY_WRITE_ERROR => Some(RelayEndReason::WriteError),
            RELAY_EOF_WITHOUT_GUEST_EXIT => Some(RelayEndReason::EofWithoutGuestExit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RunFailure {
    Admission,
    ModelRequired,
    SubscriptionRefreshFailed,
    ModelUnavailable,
    ModelRejected,
    ModelAccountRefused {
        refusal: ModelKeyRefusal,
    },
    ToolDenied,
    ToolStaleGrant,
    ToolTimedOut,
    ToolCancelled,
    ToolResultRejected,
    ToolPathRejected,
    ToolLimitExceeded,
    ToolProtocolRejected,
    ToolStreamRejected,
    ToolServerActivationRejected,
    ToolServerLaunchRejected,
    KeyAccountAnswerRequired,
    InvalidRequest,
    InvalidRequestAt(InvalidRequestSite),
    Validation {
        reason: String,
    },
    OutputUnread,
    EnvironmentConfigurationInvalid,
    EnvironmentConfigurationVersion,
    EnvironmentRepositoryUnavailable,
    EnvironmentSetupUnsupported,
    EnvironmentSetupFailed,
    EnvironmentSetupTimedOut,
    EnvironmentNetworkUnavailable,
    EnvironmentLayerUnavailable,
    EnvironmentRestoreUnavailable,
    EnvironmentOverlayUnavailable,
    IsolationUnavailable,
    ForkConfirmationRequired,
    LeaseOccupied,
    LeaseFenced,
    WorktreeChanged,
    SourceUnavailable,
    ParentFlowEnded,
    SessionUnavailable,
    InboxDeliveryFailed,
    InboxRelayUnavailable,
    InboxRelayExited {
        reason: Option<RelayEndReason>,
    },
    AgentCliExited {
        code: i32,
        diagnostic: Option<CliExitDiagnostic>,
        #[serde(rename = "stderrTail")]
        stderr_tail: Option<CliStderrTail>,
        #[serde(rename = "relayReason")]
        relay_reason: Option<RelayEndReason>,
    },
    InboxProtocolRejected,
    UserLayerBaseIncompatible,
    StagedBundleMismatch {
        path: String,
        #[serde(rename = "expectedSha256")]
        expected_sha256: String,
        #[serde(rename = "actualSha256")]
        actual_sha256: String,
        #[serde(rename = "expectedBytes")]
        expected_bytes: usize,
        #[serde(rename = "actualBytes")]
        actual_bytes: usize,
    },
    RunnerLost,
    AppClosed,
    AppClosedLeftoversEnded,
    RunnerHostRejected {
        cause: Box<shared_errors::HostFailureCause>,
    },
    RunnerStageFailed {
        stage: MicroVmStage,
    },
    RunnerFailed,
    OutputInvalid {
        cause: Box<AgentRunOutputInvalidCause>,
    },
    RunnerExitCode {
        code: i32,
    },
    EgressSocketStalled,
    LimitAttemptsExhausted,
    StopUnconfirmed,
    Persistence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BoundedText(String);

impl BoundedText {
    pub fn new(value: String) -> Result<Self> {
        Self::try_from(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BoundedText {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        if !valid_tool_text(&value, MAX_AGENT_RUN_TEXT_BYTES, true) {
            return Err(Error::invalid_agent_run(InvalidRequestSite::AgentRunTextInvalid));
        }
        Ok(Self(value))
    }
}

impl From<BoundedText> for String {
    fn from(value: BoundedText) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentContextRef(String);

impl AgentContextRef {
    pub fn new(value: String) -> Result<Self> {
        Self::try_from(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentContextRef {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        let valid_host = value.strip_prefix(HOST_CONTEXT_REF_PREFIX).is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        });
        let valid_oid = value.strip_prefix(OID_CONTEXT_REF_PREFIX).is_some_and(valid_tool_oid);
        if value.len() > MAX_AGENT_CONTEXT_REF_BYTES || !(valid_host || valid_oid) {
            return Err(Error::invalid_agent_run(InvalidRequestSite::AgentContextRefInvalid));
        }
        Ok(Self(value))
    }
}

impl From<AgentContextRef> for String {
    fn from(value: AgentContextRef) -> Self {
        value.0
    }
}

fn de_bounded_refs<'de, D, T, const MAX: usize>(
    deserializer: D,
) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct BoundedRefs<T, const MAX: usize>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for BoundedRefs<T, MAX> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a bounded set of agent references")
        }

        fn visit_seq<A: SeqAccess<'de>>(
            self,
            mut sequence: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut refs = Vec::new();
            loop {
                if refs.len() == MAX {
                    if sequence.next_element::<IgnoredAny>()?.is_some() {
                        return Err(A::Error::custom("too many agent references"));
                    }
                    return Ok(refs);
                }
                match sequence.next_element::<T>()? {
                    Some(reference) => refs.push(reference),
                    None => return Ok(refs),
                }
            }
        }
    }

    deserializer.deserialize_seq(BoundedRefs::<T, MAX>(PhantomData))
}

fn de_context_refs<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<AgentContextRef>, D::Error> {
    de_bounded_refs::<D, AgentContextRef, MAX_AGENT_CONTEXT_REFS>(deserializer)
}

fn de_proposals<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Vec<AgentProposalDraftRef>, D::Error> {
    de_bounded_refs::<D, AgentProposalDraftRef, MAX_AGENT_PROPOSAL_DRAFT_REFS>(deserializer)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAgentRunInput")]
pub struct AgentRunInput {
    instructions: BoundedText,
    context_refs: Vec<AgentContextRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conflict_bundle: Option<crate::ConflictAgentBundle>,
    #[serde(default)]
    provider_model: Option<crate::agent_tooling::ModelField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected_cli: Option<crate::AgentCli>,
    #[serde(default)]
    account_pin: Option<AccountId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAgentRunInput {
    instructions: BoundedText,
    #[serde(deserialize_with = "de_context_refs")]
    context_refs: Vec<AgentContextRef>,
    #[serde(default)]
    conflict_bundle: Option<crate::ConflictAgentBundle>,
    #[serde(default)]
    provider_model: Option<crate::agent_tooling::ModelField>,
    #[serde(default)]
    selected_cli: Option<crate::AgentCli>,
    #[serde(default)]
    account_pin: Option<AccountId>,
}

impl AgentRunInput {
    pub fn new(instructions: BoundedText, context_refs: Vec<AgentContextRef>) -> Result<Self> {
        if instructions.as_str().trim().is_empty() {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunInputInstructionsInvalid));
        }
        if context_refs.len() > MAX_AGENT_CONTEXT_REFS {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunInputContextRefsInvalid));
        }
        Ok(Self {
            instructions,
            context_refs,
            conflict_bundle: None,
            provider_model: None,
            selected_cli: None,
            account_pin: None,
        })
    }

    pub fn with_conflict_bundle(mut self, bundle: crate::ConflictAgentBundle) -> Self {
        self.conflict_bundle = Some(bundle);
        self
    }

    pub fn conflict_bundle(&self) -> Option<&crate::ConflictAgentBundle> {
        self.conflict_bundle.as_ref()
    }

    pub fn with_provider_model(mut self, provider_model: crate::agent_tooling::ModelField) -> Self {
        self.provider_model = Some(provider_model);
        self
    }

    pub fn provider_model(&self) -> Option<&crate::agent_tooling::ModelField> {
        self.provider_model.as_ref()
    }

    pub fn with_selected_cli(mut self, selected_cli: crate::AgentCli) -> Self {
        self.selected_cli = Some(selected_cli);
        self
    }

    pub fn selected_cli(&self) -> Option<crate::AgentCli> {
        self.selected_cli
    }

    pub fn with_account_pin(mut self, account_pin: AccountId) -> Self {
        self.account_pin = Some(account_pin);
        self
    }

    pub fn account_pin(&self) -> Option<&AccountId> {
        self.account_pin.as_ref()
    }

    pub fn instructions(&self) -> &BoundedText {
        &self.instructions
    }

    pub fn with_instructions(mut self, instructions: BoundedText) -> Self {
        self.instructions = instructions;
        self
    }

    pub fn context_refs(&self) -> &[AgentContextRef] {
        &self.context_refs
    }

    pub fn validate(&self) -> Result<()> {
        if self.instructions.as_str().trim().is_empty() {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunInputInstructionsInvalid));
        }
        if self.context_refs.len() > MAX_AGENT_CONTEXT_REFS {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunInputContextRefsInvalid));
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestAgentRunInput<'a, F: Serialize> {
    instructions: &'a BoundedText,
    context_refs: &'a [AgentContextRef],
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict_bundle_file: Option<&'a F>,
    provider_model: Option<&'a crate::agent_tooling::ModelField>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_cli: Option<crate::AgentCli>,
    account_pin: Option<&'a AccountId>,
}

impl AgentRunInput {
    pub fn guest_view<'a, F: Serialize>(
        &'a self,
        conflict_bundle_file: Option<&'a F>,
    ) -> GuestAgentRunInput<'a, F> {
        GuestAgentRunInput {
            instructions: &self.instructions,
            context_refs: &self.context_refs,
            conflict_bundle_file,
            provider_model: self.provider_model.as_ref(),
            selected_cli: self.selected_cli,
            account_pin: self.account_pin.as_ref(),
        }
    }
}

impl TryFrom<WireAgentRunInput> for AgentRunInput {
    type Error = Error;

    fn try_from(wire: WireAgentRunInput) -> Result<Self> {
        let mut input = Self::new(wire.instructions, wire.context_refs)?;
        input.conflict_bundle = wire.conflict_bundle;
        input.provider_model = wire.provider_model;
        input.selected_cli = wire.selected_cli;
        input.account_pin = wire.account_pin;
        Ok(input)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunTerminal {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunOutputTruncation {
    pub dropped_bytes: u64,
    pub replaced_control_characters: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAgentRunOutput")]
pub struct AgentRunOutput {
    text: BoundedText,
    proposals: Vec<AgentProposalDraftRef>,
    terminal: RunTerminal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    truncation: Option<AgentRunOutputTruncation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAgentRunOutput {
    text: BoundedText,
    #[serde(deserialize_with = "de_proposals")]
    proposals: Vec<AgentProposalDraftRef>,
    terminal: RunTerminal,
    #[serde(default)]
    truncation: Option<AgentRunOutputTruncation>,
}

impl AgentRunOutput {
    pub fn new(
        text: BoundedText,
        proposals: Vec<AgentProposalDraftRef>,
        terminal: RunTerminal,
    ) -> Result<Self> {
        if proposals.len() > MAX_AGENT_PROPOSAL_DRAFT_REFS {
            return Err(invalid_request());
        }
        Ok(Self { text, proposals, terminal, truncation: None })
    }

    pub fn text(&self) -> &BoundedText {
        &self.text
    }

    pub fn proposals(&self) -> &[AgentProposalDraftRef] {
        &self.proposals
    }

    pub fn terminal(&self) -> RunTerminal {
        self.terminal
    }

    pub fn with_truncation(mut self, truncation: AgentRunOutputTruncation) -> Self {
        self.truncation = Some(truncation);
        self
    }

    pub fn truncation(&self) -> Option<AgentRunOutputTruncation> {
        self.truncation
    }
}

impl TryFrom<WireAgentRunOutput> for AgentRunOutput {
    type Error = Error;

    fn try_from(wire: WireAgentRunOutput) -> Result<Self> {
        let mut output = Self::new(wire.text, wire.proposals, wire.terminal)?;
        output.truncation = wire.truncation;
        Ok(output)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAgentRunRequest")]
pub struct AgentRunRequest {
    pub run_id: AgentRunId,
    pub repository_path: String,
    pub kind: RunKind,
    pub task_ref: String,
    pub display_name: Option<String>,
    pub provider: Option<String>,
    pub ticket_ref: Option<String>,
    pub required_isolation: IsolationClass,
    pub input: AgentRunInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAgentRunRequest {
    run_id: AgentRunId,
    repository_path: String,
    kind: RunKind,
    task_ref: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    ticket_ref: Option<String>,
    required_isolation: IsolationClass,
    input: AgentRunInput,
}

impl AgentRunRequest {
    pub fn new(
        run_id: AgentRunId,
        repository_path: String,
        kind: RunKind,
        task_ref: String,
        required_isolation: IsolationClass,
        input: AgentRunInput,
    ) -> Result<Self> {
        validate_agent_run_repository_path(&repository_path)?;
        if matches!(kind, RunKind::UserLayerBuild | RunKind::AccountSignIn) {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunKindUnsupported));
        }
        if !valid_text(&task_ref, MAX_TASK_REF_BYTES) {
            return Err(Error::AgentRun {
                reason: AgentRunError::InvalidRequestField { field: AgentRunRequestField::TaskRef },
            });
        }
        input.validate()?;
        if kind != RunKind::Conflict && input.conflict_bundle().is_some() {
            return Err(Error::invalid_agent_run(InvalidRequestSite::ConflictBundleKindMismatch));
        }
        Ok(Self {
            run_id,
            repository_path,
            kind,
            task_ref,
            display_name: None,
            provider: None,
            ticket_ref: None,
            required_isolation,
            input,
        })
    }

    pub fn with_origin(
        mut self,
        display_name: Option<String>,
        provider: Option<String>,
        ticket_ref: Option<String>,
    ) -> Result<Self> {
        validate_origin(&display_name, &provider, &ticket_ref)?;
        self.display_name = display_name;
        self.provider = provider;
        self.ticket_ref = ticket_ref;
        Ok(self)
    }
}

impl TryFrom<WireAgentRunRequest> for AgentRunRequest {
    type Error = Error;

    fn try_from(wire: WireAgentRunRequest) -> Result<Self> {
        Self::new(
            wire.run_id,
            wire.repository_path,
            wire.kind,
            wire.task_ref,
            wire.required_isolation,
            wire.input,
        )?
        .with_origin(wire.display_name, wire.provider, wire.ticket_ref)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAgentRun")]
pub struct AgentRun {
    pub run_id: AgentRunId,
    pub run_group_id: RunGroupId,
    pub repository_id: String,
    pub display_name: Option<String>,
    pub provider: Option<String>,
    pub ticket_ref: Option<String>,
    pub worktree_id: Option<WorktreeId>,
    pub worktree_path: Option<String>,
    pub kind: RunKind,
    pub state: RunState,
    pub required_isolation: IsolationClass,
    pub actual_isolation: Option<IsolationClass>,
    pub attempt: RunAttempt,
    pub revision: u64,
    pub disposition: WorktreeDisposition,
    pub failure: Option<RunFailure>,
    pub waiting_reset_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAgentRun {
    run_id: AgentRunId,
    run_group_id: RunGroupId,
    repository_id: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    ticket_ref: Option<String>,
    worktree_id: Option<WorktreeId>,
    worktree_path: Option<String>,
    kind: RunKind,
    state: RunState,
    required_isolation: IsolationClass,
    actual_isolation: Option<IsolationClass>,
    attempt: RunAttempt,
    revision: u64,
    disposition: WorktreeDisposition,
    failure: Option<RunFailure>,
    waiting_reset_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl TryFrom<WireAgentRun> for AgentRun {
    type Error = Error;

    fn try_from(wire: WireAgentRun) -> Result<Self> {
        let run = Self {
            run_id: wire.run_id,
            run_group_id: wire.run_group_id,
            repository_id: wire.repository_id,
            display_name: wire.display_name,
            provider: wire.provider,
            ticket_ref: wire.ticket_ref,
            worktree_id: wire.worktree_id,
            worktree_path: wire.worktree_path,
            kind: wire.kind,
            state: wire.state,
            required_isolation: wire.required_isolation,
            actual_isolation: wire.actual_isolation,
            attempt: wire.attempt,
            revision: wire.revision,
            disposition: wire.disposition,
            failure: wire.failure,
            waiting_reset_at_ms: wire.waiting_reset_at_ms,
            created_at_ms: wire.created_at_ms,
            updated_at_ms: wire.updated_at_ms,
        };
        run.validate()?;
        Ok(run)
    }
}

impl AgentRun {
    pub fn validate(&self) -> Result<()> {
        validate_repository_id(&self.repository_id)?;
        validate_origin(&self.display_name, &self.provider, &self.ticket_ref)?;
        if let Some(RunFailure::StagedBundleMismatch {
            path, expected_sha256, actual_sha256, ..
        }) = self.failure.as_ref()
            && (!valid_absolute_path(path, MAX_WORKTREE_PATH_BYTES)
                || [expected_sha256, actual_sha256].iter().any(|digest| {
                    digest.len() != SHA256_HEX_BYTES
                        || !digest.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                }))
        {
            return Err(invalid_request());
        }
        if self.worktree_id.is_some() != self.worktree_path.is_some()
            || self
                .worktree_path
                .as_deref()
                .is_some_and(|path| !valid_absolute_path(path, MAX_WORKTREE_PATH_BYTES))
            || self.updated_at_ms < self.created_at_ms
            || (self.state == RunState::WaitingForAccount) != self.waiting_reset_at_ms.is_some()
            || self.waiting_reset_at_ms.is_some_and(|reset| reset <= 0)
            || matches!(&self.failure, Some(RunFailure::AgentCliExited { code: 0, .. }))
        {
            return Err(invalid_request());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRunStep {
    pub run_id: AgentRunId,
    pub sequence: u64,
    pub event_sequence: u64,
    pub attempt: RunAttempt,
    pub revision: u64,
    pub run_state: RunState,
    pub kind: RunStepKind,
    pub state: RunStepState,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub failure: Option<RunFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAgentRunPage")]
pub struct AgentRunPage {
    rows: Vec<AgentRun>,
    next_cursor: Option<String>,
}

impl AgentRunPage {
    pub fn new(rows: Vec<AgentRun>, next_cursor: Option<String>) -> Result<Self> {
        if rows.len() > MAX_PAGE_ROWS
            || next_cursor.as_deref().is_some_and(|cursor| {
                cursor.is_empty()
                    || cursor.len() > MAX_CURSOR_BYTES
                    || !cursor.bytes().all(|byte| byte.is_ascii_graphic())
            })
        {
            return Err(invalid_request());
        }
        for row in &rows {
            row.validate()?;
        }
        Ok(Self { rows, next_cursor })
    }

    pub fn rows(&self) -> &[AgentRun] {
        &self.rows
    }

    pub fn next_cursor(&self) -> Option<&str> {
        self.next_cursor.as_deref()
    }

    pub fn into_parts(self) -> (Vec<AgentRun>, Option<String>) {
        (self.rows, self.next_cursor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAgentRunPage {
    rows: Vec<AgentRun>,
    next_cursor: Option<String>,
}

impl TryFrom<WireAgentRunPage> for AgentRunPage {
    type Error = Error;

    fn try_from(wire: WireAgentRunPage) -> Result<Self> {
        Self::new(wire.rows, wire.next_cursor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRunEvent {
    pub run_id: AgentRunId,
    pub state: RunState,
    pub revision: u64,
    pub sequence: u64,
    pub failure: Option<RunFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunReplay {
    pub events: Vec<AgentRunEvent>,
    pub next_sequence: u64,
    pub gap_after_sequence: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireAgentWorktreeOwner")]
pub struct AgentWorktreeOwner {
    pub repository_id: String,
    pub worktree_id: WorktreeId,
    pub worktree_path: String,
    pub run_id: AgentRunId,
    pub state: RunState,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireAgentWorktreeOwner {
    repository_id: String,
    worktree_id: WorktreeId,
    worktree_path: String,
    run_id: AgentRunId,
    state: RunState,
}

impl TryFrom<WireAgentWorktreeOwner> for AgentWorktreeOwner {
    type Error = Error;

    fn try_from(wire: WireAgentWorktreeOwner) -> Result<Self> {
        if !valid_text(&wire.repository_id, MAX_REPOSITORY_ID_BYTES)
            || !valid_absolute_path(&wire.worktree_path, MAX_WORKTREE_PATH_BYTES)
        {
            return Err(invalid_request());
        }
        Ok(Self {
            repository_id: wire.repository_id,
            worktree_id: wire.worktree_id,
            worktree_path: wire.worktree_path,
            run_id: wire.run_id,
            state: wire.state,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentWorktreeAvailability {
    Available,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWorktreeOwnership {
    pub worktree: Worktree,
    pub owner: Option<AgentWorktreeOwner>,
    pub availability: AgentWorktreeAvailability,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "value")]
pub enum AgentWorktreeOwnershipSnapshot {
    Available {
        rows: Vec<AgentWorktreeOwnership>,
    },
    RepositoryUnavailable {
        #[serde(rename = "repositoryPath")]
        repository_path: String,
    },
}
