use std::fmt;

use crate::account_registry::AccountToolKind;
use crate::{AgentToolingRejection, InvalidRequestSite, MicroVmRefusal};

const ISOLATION_REASON_SEPARATOR: &str = ": ";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentRunError {
    #[error("agent environment configuration is invalid")]
    EnvironmentConfigurationInvalid,
    #[error("agent environment configuration version is unsupported")]
    EnvironmentConfigurationVersion,
    #[error("agent environment repository is unavailable")]
    EnvironmentRepositoryUnavailable,
    #[error("agent environment setup command is unsupported in the guest")]
    EnvironmentSetupUnsupported,
    #[error("agent environment setup failed")]
    EnvironmentSetupFailed,
    #[error("agent environment setup timed out")]
    EnvironmentSetupTimedOut,
    #[error("agent environment network policy cannot be enforced")]
    EnvironmentNetworkUnavailable,
    #[error("agent environment approval changed before it was recorded")]
    EnvironmentNetworkApprovalMismatch,
    #[error(
        "{refusal}{commit} before starting an agent run",
        refusal = crate::ENVIRONMENT_APPROVAL_REFUSAL
    )]
    EnvironmentApprovalRequired { commit: String },
    #[error("agent environment toolchain layer is unavailable")]
    EnvironmentLayerUnavailable,
    #[error("agent environment snapshot restore is unavailable")]
    EnvironmentRestoreUnavailable,
    #[error("agent environment overlay mount is unavailable")]
    EnvironmentOverlayUnavailable,
    #[error("the agent machine could not set up its runtime: {report}")]
    GuestRuntimeSetupFailed { report: String },
    #[error("agent run request is invalid at {site}")]
    InvalidRequest { site: InvalidRequestSite },
    #[error("agent run request field {field} is invalid")]
    InvalidRequestField { field: AgentRunRequestField },
    #[error("agent run requires a model")]
    ModelRequired,
    #[error("agent run {run_id} was not found")]
    NotFound { run_id: String },
    #[error("agent run cannot transition from {from} to {to}")]
    InvalidTransition { from: String, to: String },
    #[error("agent run {run_id} has a different revision")]
    RevisionConflict { run_id: String },
    #[error("agent run {run_id} was already admitted")]
    AlreadyAdmitted { run_id: String },
    #[error("agent run {run_id} step conflicts with a recorded step")]
    StepConflict { run_id: String },
    #[error("agent run capacity is exhausted")]
    Capacity,
    #[error("every eligible model account is cooling and waiting was declined")]
    PoolCooling,
    #[error("no model accounts are configured")]
    PoolNoAccounts,
    #[error("model account credential is unavailable")]
    AccountCredentialUnavailable,
    #[error(
        "the model account has no valid sign-in for this run; sign in again in Settings, Model providers"
    )]
    SubscriptionRefreshFailed,
    #[error("agent run {run_id} exhausted its limit attempts after {attempts} starts")]
    LimitAttemptsExhausted { run_id: String, attempts: u64 },
    #[error("agent run {run_id} reached the model pool binding cap with {bindings} bindings")]
    PoolBindingCapExceeded { run_id: String, bindings: u64 },
    #[error(
        "required agent run isolation {required} is unavailable{}",
        IsolationRefusalReason(.micro_vm_refusal)
    )]
    IsolationUnavailable { required: String, micro_vm_refusal: Option<MicroVmRefusal> },
    #[error("agent worktree requires filter {driver} for {path_count} paths")]
    FilteredWorktreeUnavailable { driver: String, path_count: usize },
    #[error("agent run {run_id} has no recorded microVM session")]
    SessionUnavailable { run_id: String },
    #[error("repository lease is occupied by {owner} on task {task_id}")]
    LeaseOccupied { owner: String, task_id: String },
    #[error("agent run {run_id} attempt {attempt} was fenced")]
    LeaseFenced { run_id: String, attempt: u64 },
    #[error("the run's changes hold a sign-in token and were not committed")]
    CredentialInChanges,
    #[error("the run's changes hold a nested repository and were not committed")]
    NestedRepositoryInChanges,
    #[error(
        "Antigravity needs you to accept Google's terms first: sign in again under Model providers"
    )]
    AntigravityTermsUnconfirmed,
    #[error("{tool} account {account} has to be signed in for the virtual machine first")]
    VmSignInRequired { account: String, tool: AccountToolKind },
    #[error("every virtual machine sign-in of {tool} account {account} is in use")]
    VmSignInsInUse { account: String, tool: AccountToolKind },
    #[error("agent run {run_id} worktree identity changed")]
    WorktreeChanged { run_id: String },
    #[error("agent run {run_id} runner was lost")]
    RunnerLost { run_id: String },
    #[error("agent run {run_id} failed: {failure}")]
    RunFailed { run_id: String, failure: String },
    #[error("agent run {run_id} has no durable input")]
    InputUnavailable { run_id: String },
    #[error("agent run {run_id} output requires a verified artifact reference")]
    ArtifactReferenceRequired { run_id: String },
    #[error("agent run {run_id} output has no verified terminal")]
    OutputTerminalMissing { run_id: String },
    #[error("agent run {run_id} has no validated output")]
    NoOutput { run_id: String },
    #[error("agent run {run_id} output is invalid or truncated: {cause}")]
    OutputInvalid { run_id: String, cause: Box<AgentRunOutputInvalidCause> },
    #[error("agent run {run_id} has unread output")]
    OutputUnread { run_id: String },
    #[error("agent run {run_id} runner stop is unconfirmed")]
    StopUnconfirmed { run_id: String },
    #[error("agent run persistence failed")]
    Persistence,
    #[error("secure agent run identifier generation failed")]
    RandomUnavailable,
    #[error("no agent starts in this repository")]
    RunsNotAllowed { repository_id: String },
    #[error("repository {repository_id} has no agent run choice yet")]
    ChoiceRequired { repository_id: String },
    #[error(
        "commit {head_commit} in repository {repository_id} comes from outside the repository and needs confirmation"
    )]
    ForkConfirmationRequired { repository_id: String, head_commit: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AgentRunOutputInvalidCause {
    #[error("output exceeds the text budget")]
    TextBudget,
    #[error("stderr exceeds the text budget")]
    StderrBudget,
    #[error("a CLI record exceeds the record size limit")]
    CliRecordTooLarge,
    #[error("a CLI record was rejected: {rejection}{}", RefusedTool(.tool))]
    CliRecordRejected {
        rejection: AgentToolingRejection,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<String>,
    },
    #[error("a CLI event is unknown{} (sha256:{sha256})", CliRecordName(.kind, .subtype))]
    CliEventUnknown {
        sha256: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtype: Option<String>,
    },
    #[error("a CLI record is malformed")]
    CliRecordMalformed,
    #[error("guest output was truncated by {dropped_bytes} bytes")]
    GuestOutputTruncated {
        #[serde(rename = "droppedBytes")]
        dropped_bytes: u64,
    },
    #[error("guest output exceeded the frame limit")]
    FrameLimitExceeded,
    #[error("egress to {host} was denied")]
    EgressDenied { host: String },
    #[error("{host} could not be reached")]
    EgressUnreachable { host: String },
    #[error("stdout is not UTF-8")]
    StdoutNotUtf8,
    #[error("stderr is not UTF-8")]
    StderrNotUtf8,
    #[error("output text was rejected by its bounds")]
    BoundedTextRejected,
    #[error("CLI session identifier redaction failed")]
    SessionRedactionFailed,
    #[error("guest serial console tail exceeds its bound")]
    GuestSerialTailTooLarge,
}

struct RefusedTool<'a>(&'a Option<String>);

impl fmt::Display for RefusedTool<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(tool) => write!(formatter, " (tool {tool})"),
            None => Ok(()),
        }
    }
}

struct CliRecordName<'a>(&'a Option<String>, &'a Option<String>);

impl fmt::Display for CliRecordName<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(kind) = self.0 {
            write!(formatter, ", type {kind}")?;
        }
        if let Some(subtype) = self.1 {
            write!(formatter, ", subtype {subtype}")?;
        }
        Ok(())
    }
}

struct IsolationRefusalReason<'a>(&'a Option<MicroVmRefusal>);

impl fmt::Display for IsolationRefusalReason<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(refusal) => write!(formatter, "{ISOLATION_REASON_SEPARATOR}{refusal}"),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRunRequestField {
    TaskRef,
    LocalTaskRef,
}

impl std::fmt::Display for AgentRunRequestField {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::TaskRef => "taskRef",
            Self::LocalTaskRef => "localTaskRef",
        })
    }
}
