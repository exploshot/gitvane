use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

use companion_client::RunEvent as CoreRunEvent;
use companion_client::{CompanionClient as CoreClient, ConnectionState as CoreConnectionState};
use companion_client::{PairedComputer as CorePairedComputer, PairedHost};
use shared_errors::{CompanionRejection, Error as CoreError, TransportCause};
use shared_types::check_outcome::CheckOutcome as CoreCheckOutcome;
use shared_types::companion::{
    COMPANION_PROTOCOL, CompanionAction as CoreAction, CompanionActionRecord as CoreActionRecord,
    CompanionAgentOptions as CoreAgentOptions, CompanionAgentPlace as CoreAgentPlace,
    CompanionAgentTask as CoreAgentTask, CompanionAgentWork as CoreAgentWork,
    CompanionAgentWrite as CoreAgentWrite, CompanionAnchor as CoreAnchor,
    CompanionApproval as CoreApproval, CompanionBranch as CoreBranch,
    CompanionCapability as CoreCapability, CompanionChange as CoreChange,
    CompanionChanges as CoreChanges, CompanionCommit as CoreCommit,
    CompanionDashboard as CoreDashboard, CompanionDashboardRow as CoreDashboardRow,
    CompanionDeviceInfo as CoreDeviceInfo, CompanionDiffContent as CoreDiffContent,
    CompanionDiffLine as CoreDiffLine, CompanionDiffLineKind as CoreDiffLineKind,
    CompanionFileComment as CoreFileComment, CompanionFileDiff as CoreFileDiff,
    CompanionHistory as CoreHistory, CompanionHistoryCursor as CoreHistoryCursor,
    CompanionInbox as CoreInbox, CompanionInboxItem as CoreInboxItem,
    CompanionInboxReason as CoreInboxReason, CompanionIssue as CoreIssue,
    CompanionIssueChange as CoreIssueChange, CompanionIssueList as CoreIssueList,
    CompanionIssueQuery as CoreIssueQuery, CompanionIssueRow as CoreIssueRow,
    CompanionIssueWrite as CoreIssueWrite, CompanionMergeBlocker as CoreMergeBlocker,
    CompanionNewPullRequest as CoreNewPullRequest, CompanionOutcome as CoreOutcome,
    CompanionPullBranches as CorePullBranches, CompanionPullRequest as CorePullRequest,
    CompanionPullRequestWrite as CorePullRequestWrite, CompanionPullText as CorePullText,
    CompanionRefs as CoreRefs, CompanionRepository as CoreRepository,
    CompanionRepositoryState as CoreRepositoryState, CompanionRepositoryWork as CoreRepositoryWork,
    CompanionRepositoryWrite as CoreRepositoryWrite, CompanionReview as CoreReview,
    CompanionReviewComment as CoreReviewComment, CompanionReviewFile as CoreReviewFile,
    CompanionReviewSummary as CoreReviewSummary, CompanionReviewWrite as CoreReviewWrite,
    CompanionRewrite as CoreRewrite, CompanionRewritePreview as CoreRewritePreview,
    CompanionRun as CoreRun, CompanionRunStep as CoreRunStep, CompanionStashes as CoreStashes,
    CompanionStatus as CoreStatus, CompanionSwitchChoice as CoreSwitchChoice,
    CompanionToolCall as CoreToolCall, CompanionVerdict as CoreVerdict,
    CompanionWorkBlocker as CoreWorkBlocker, CompanionWorkFile as CoreWorkFile,
    CompanionWorkNote as CoreWorkNote, CompanionWorkspace as CoreWorkspace,
    CompanionWorktree as CoreWorktree, CompanionWrite as CoreWrite,
    CompanionWriting as CoreWriting, valid_relay_scheme,
};
use shared_types::flow::FlowExecutionState as CoreFlowExecutionState;
use shared_types::provider::ProviderMergeMethod as CoreMergeMethod;
use shared_types::{
    AgentRunId, DiffFileStatus as CoreFileChange, PrQueryState as CoreReviewState,
    PrReviewDecision as CoreReviewDecision, RunKind as CoreRunKind, RunState as CoreRunState,
    RunStepKind as CoreRunStepKind, RunStepState as CoreRunStepState,
};
use zeroize::Zeroizing;

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CompanionError {
    #[error("the computer refused the request: {code}")]
    Refused { code: String },
    #[error("this phone is not paired with the computer")]
    NotPaired,
    #[error("no connection to the computer is open now")]
    NotConnected,
    #[error("the computer did not answer")]
    Unanswered,
    #[error("the request is too large to send")]
    RequestTooLarge,
    #[error("the computer's reply could not be read")]
    MalformedReply,
    #[error("the key is not 32 bytes long")]
    InvalidKey,
    #[error("the computer's address is invalid")]
    InvalidAddress,
    #[error("the code is from another version of GitVane")]
    OtherVersion,
    #[error("this is not the computer this phone paired with")]
    WrongComputer,
}

fn map_error(error: CoreError) -> CompanionError {
    match error {
        CoreError::Companion { reason: CompanionRejection::NotPaired } => CompanionError::NotPaired,
        CoreError::Companion { reason: CompanionRejection::NotConnected } => {
            CompanionError::NotConnected
        }
        CoreError::Companion {
            reason: CompanionRejection::NoAddress | CompanionRejection::LinkInvalid,
        } => CompanionError::InvalidAddress,
        CoreError::Companion { reason: CompanionRejection::LinkUnsupported } => {
            CompanionError::OtherVersion
        }
        CoreError::Companion { reason: CompanionRejection::MalformedRequest } => {
            CompanionError::RequestTooLarge
        }
        CoreError::Companion { .. } => CompanionError::Refused { code: error.code().to_owned() },
        CoreError::RemoteCall { code, .. } => CompanionError::Refused { code: code.to_owned() },
        CoreError::Transport { cause: TransportCause::Protocol, .. } => {
            CompanionError::MalformedReply
        }
        CoreError::Transport { cause: TransportCause::HostKey, .. } => {
            CompanionError::WrongComputer
        }
        CoreError::Transport { .. } => CompanionError::Unanswered,
        other => CompanionError::Refused { code: other.code().to_owned() },
    }
}

#[derive(uniffi::Record)]
pub struct ComputerAddress {
    pub node: String,
    pub relay: Option<String>,
    pub addresses: Vec<String>,
    #[uniffi(default = None)]
    pub own_relay: Option<String>,
}

impl TryFrom<ComputerAddress> for PairedHost {
    type Error = CompanionError;

    fn try_from(address: ComputerAddress) -> Result<Self, Self::Error> {
        let addresses = address
            .addresses
            .iter()
            .map(|address| address.parse::<SocketAddr>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| CompanionError::InvalidAddress)?;
        let (relay, relay_pinned) = match address.own_relay {
            Some(own) => (Some(own), true),
            None => (address.relay, false),
        };
        if relay.as_deref().is_some_and(|relay| !valid_relay_scheme(relay)) {
            return Err(CompanionError::InvalidAddress);
        }
        Ok(PairedHost { node: address.node, relay, relay_pinned, addresses })
    }
}

#[derive(uniffi::Record)]
pub struct PairedComputer {
    pub host: String,
    pub capabilities: Vec<CompanionCapability>,
}

impl From<CorePairedComputer> for PairedComputer {
    fn from(paired: CorePairedComputer) -> Self {
        Self { host: paired.host, capabilities: capability_list(&paired.capabilities) }
    }
}

#[derive(uniffi::Enum)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Silent,
    Unreachable,
    Busy,
    HostFailed,
    NotPaired,
}

impl From<CoreConnectionState> for ConnectionState {
    fn from(state: CoreConnectionState) -> Self {
        match state {
            CoreConnectionState::Connecting => Self::Connecting,
            CoreConnectionState::Connected => Self::Connected,
            CoreConnectionState::Silent => Self::Silent,
            CoreConnectionState::Unreachable => Self::Unreachable,
            CoreConnectionState::Busy => Self::Busy,
            CoreConnectionState::HostFailed => Self::HostFailed,
            CoreConnectionState::NotPaired => Self::NotPaired,
        }
    }
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CompanionCapability {
    DecideApprovals,
    CancelRuns,
    SteerRuns,
    SubmitReviews,
    ReadToolOutput,
    DecideToolCalls,
    WriteReviews,
    ManagePullRequests,
    MergePullRequests,
    WriteIssues,
    ChangeRepository,
    SyncRepository,
    RewriteRepository,
    OverwriteRemote,
    StartAgents,
}

impl From<CoreCapability> for CompanionCapability {
    fn from(capability: CoreCapability) -> Self {
        match capability {
            CoreCapability::DecideApprovals => Self::DecideApprovals,
            CoreCapability::CancelRuns => Self::CancelRuns,
            CoreCapability::SteerRuns => Self::SteerRuns,
            CoreCapability::SubmitReviews => Self::SubmitReviews,
            CoreCapability::ReadToolOutput => Self::ReadToolOutput,
            CoreCapability::DecideToolCalls => Self::DecideToolCalls,
            CoreCapability::WriteReviews => Self::WriteReviews,
            CoreCapability::ManagePullRequests => Self::ManagePullRequests,
            CoreCapability::MergePullRequests => Self::MergePullRequests,
            CoreCapability::WriteIssues => Self::WriteIssues,
            CoreCapability::ChangeRepository => Self::ChangeRepository,
            CoreCapability::SyncRepository => Self::SyncRepository,
            CoreCapability::RewriteRepository => Self::RewriteRepository,
            CoreCapability::OverwriteRemote => Self::OverwriteRemote,
            CoreCapability::StartAgents => Self::StartAgents,
        }
    }
}

#[uniffi::export]
pub fn companion_protocol() -> u32 {
    COMPANION_PROTOCOL
}

#[derive(uniffi::Record)]
pub struct CompanionRunList {
    pub runs: Vec<CompanionRun>,
    pub unknown: u32,
}

#[uniffi::export]
pub fn companion_capabilities() -> Vec<CompanionCapability> {
    CoreCapability::ALL.into_iter().map(CompanionCapability::from).collect()
}

fn capability_list(capabilities: &BTreeSet<CoreCapability>) -> Vec<CompanionCapability> {
    capabilities.iter().copied().map(CompanionCapability::from).collect()
}

#[derive(uniffi::Record)]
pub struct CompanionDeviceInfo {
    pub host: String,
    pub version: u32,
    pub capabilities: Vec<CompanionCapability>,
    pub relay: Option<String>,
    pub addresses: Vec<String>,
}

impl From<CoreDeviceInfo> for CompanionDeviceInfo {
    fn from(device: CoreDeviceInfo) -> Self {
        Self {
            host: device.host,
            version: device.protocol,
            capabilities: capability_list(&device.capabilities),
            relay: device.relay,
            addresses: device.addresses.iter().map(SocketAddr::to_string).collect(),
        }
    }
}

#[derive(uniffi::Enum)]
pub enum CompanionOutcome {
    Started,
    Done,
    Failed { code: String },
    Noted { note: CompanionWorkNote },
    RunStarted { run_id: String },
    FlowStarted { execution: String },
}

#[derive(uniffi::Enum)]
pub enum CompanionWorkNote {
    PushedWithoutUpstream,
    SwitchedStashKept,
    HookReported,
    SwitchedStashEntryKept,
}

impl From<CoreWorkNote> for CompanionWorkNote {
    fn from(note: CoreWorkNote) -> Self {
        match note {
            CoreWorkNote::PushedWithoutUpstream => Self::PushedWithoutUpstream,
            CoreWorkNote::SwitchedStashKept => Self::SwitchedStashKept,
            CoreWorkNote::SwitchedStashEntryKept => Self::SwitchedStashEntryKept,
            CoreWorkNote::HookReported => Self::HookReported,
        }
    }
}

impl From<CoreOutcome> for CompanionOutcome {
    fn from(outcome: CoreOutcome) -> Self {
        match outcome {
            CoreOutcome::Started => Self::Started,
            CoreOutcome::Done => Self::Done,
            CoreOutcome::Failed { code } => Self::Failed { code },
            CoreOutcome::Noted { note } => Self::Noted { note: note.into() },
            CoreOutcome::RunStarted { run_id } => Self::RunStarted { run_id: run_id.to_hex() },
            CoreOutcome::FlowStarted { execution } => Self::FlowStarted { execution },
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionActionRecord {
    pub sequence: u64,
    pub capability: CompanionCapability,
    pub approve: Option<bool>,
    pub target: String,
    pub at_ms: i64,
    pub outcome: CompanionOutcome,
}

impl From<CoreActionRecord> for CompanionActionRecord {
    fn from(record: CoreActionRecord) -> Self {
        Self {
            sequence: record.sequence,
            capability: record.capability.into(),
            approve: record.approve,
            target: record.target,
            at_ms: record.at_ms,
            outcome: record.outcome.into(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionRepository {
    pub id: String,
    pub name: String,
}

impl From<CoreRepository> for CompanionRepository {
    fn from(repository: CoreRepository) -> Self {
        Self { id: repository.id, name: repository.name }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionFile {
    pub path: String,
    pub conflicted: bool,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(uniffi::Record)]
pub struct CompanionStatus {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changed: u64,
    pub conflicted: u64,
    pub staged: u64,
    pub unstaged: u64,
    pub files: Vec<CompanionFile>,
}

impl From<CoreStatus> for CompanionStatus {
    fn from(status: CoreStatus) -> Self {
        Self {
            branch: status.branch,
            head: status.head,
            ahead: status.ahead,
            behind: status.behind,
            changed: status.changed as u64,
            conflicted: status.conflicted as u64,
            staged: status.staged as u64,
            unstaged: status.unstaged as u64,
            files: status
                .files
                .into_iter()
                .map(|file| CompanionFile {
                    path: file.path,
                    conflicted: file.conflicted,
                    staged: file.staged,
                    unstaged: file.unstaged,
                })
                .collect(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionWorktree {
    pub key: String,
    pub name: String,
    pub branch: Option<String>,
    pub locked: bool,
    pub current: bool,
}

impl From<CoreWorktree> for CompanionWorktree {
    fn from(worktree: CoreWorktree) -> Self {
        Self {
            key: worktree.key,
            name: worktree.name,
            branch: worktree.branch,
            locked: worktree.locked,
            current: worktree.current,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum RunKind {
    LocalTask,
    Author,
    Reviewer,
    Conflict,
    UserLayerBuild,
}

fn to_run_kind(kind: CoreRunKind) -> Result<RunKind, CompanionError> {
    match kind {
        CoreRunKind::LocalTask => Ok(RunKind::LocalTask),
        CoreRunKind::Author => Ok(RunKind::Author),
        CoreRunKind::Reviewer => Ok(RunKind::Reviewer),
        CoreRunKind::Conflict => Ok(RunKind::Conflict),
        CoreRunKind::UserLayerBuild => Ok(RunKind::UserLayerBuild),
        CoreRunKind::AccountSignIn => Err(CompanionError::MalformedReply),
    }
}

#[derive(uniffi::Enum)]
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

impl From<CoreRunState> for RunState {
    fn from(state: CoreRunState) -> Self {
        match state {
            CoreRunState::Queued => Self::Queued,
            CoreRunState::WaitingForAccount => Self::WaitingForAccount,
            CoreRunState::Preparing => Self::Preparing,
            CoreRunState::Running => Self::Running,
            CoreRunState::Idle => Self::Idle,
            CoreRunState::Pausing => Self::Pausing,
            CoreRunState::Paused => Self::Paused,
            CoreRunState::Cancelling => Self::Cancelling,
            CoreRunState::Completed => Self::Completed,
            CoreRunState::Failed => Self::Failed,
            CoreRunState::Cancelled => Self::Cancelled,
            CoreRunState::RecoveryBlocked => Self::RecoveryBlocked,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionRun {
    pub id: String,
    pub title: Option<String>,
    pub kind: RunKind,
    pub state: RunState,
    pub revision: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn to_companion_run(run: CoreRun) -> Result<CompanionRun, CompanionError> {
    Ok(CompanionRun {
        id: run.id.to_hex(),
        title: run.title,
        kind: to_run_kind(run.kind)?,
        state: run.state.into(),
        revision: run.revision,
        created_at_ms: run.created_at_ms,
        updated_at_ms: run.updated_at_ms,
    })
}

#[derive(uniffi::Enum)]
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

impl From<CoreRunStepKind> for RunStepKind {
    fn from(kind: CoreRunStepKind) -> Self {
        match kind {
            CoreRunStepKind::Admission => Self::Admission,
            CoreRunStepKind::WorktreeCreate => Self::WorktreeCreate,
            CoreRunStepKind::RunnerStart => Self::RunnerStart,
            CoreRunStepKind::Execution => Self::Execution,
            CoreRunStepKind::EgressDenied => Self::EgressDenied,
            CoreRunStepKind::GuestExit => Self::GuestExit,
            CoreRunStepKind::OutputArtifact => Self::OutputArtifact,
            CoreRunStepKind::Pause => Self::Pause,
            CoreRunStepKind::Stop => Self::Stop,
            CoreRunStepKind::Reconcile => Self::Reconcile,
            CoreRunStepKind::WorktreeCleanup => Self::WorktreeCleanup,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum RunStepState {
    Started,
    Succeeded,
    Failed,
}

impl From<CoreRunStepState> for RunStepState {
    fn from(state: CoreRunStepState) -> Self {
        match state {
            CoreRunStepState::Started => Self::Started,
            CoreRunStepState::Succeeded => Self::Succeeded,
            CoreRunStepState::Failed => Self::Failed,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionRunStep {
    pub sequence: u64,
    pub kind: RunStepKind,
    pub state: RunStepState,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

impl From<CoreRunStep> for CompanionRunStep {
    fn from(step: CoreRunStep) -> Self {
        Self {
            sequence: step.sequence,
            kind: step.kind.into(),
            state: step.state.into(),
            started_at_ms: step.started_at_ms,
            finished_at_ms: step.finished_at_ms,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum ApprovalState {
    WaitingReview,
    WaitingDelivery,
    WaitingGateRetry,
}

fn to_approval_state(state: CoreFlowExecutionState) -> Result<ApprovalState, CompanionError> {
    match state {
        CoreFlowExecutionState::WaitingReview => Ok(ApprovalState::WaitingReview),
        CoreFlowExecutionState::WaitingDelivery => Ok(ApprovalState::WaitingDelivery),
        CoreFlowExecutionState::WaitingGateRetry => Ok(ApprovalState::WaitingGateRetry),
        _ => Err(CompanionError::MalformedReply),
    }
}

#[derive(uniffi::Record)]
pub struct CompanionApproval {
    pub execution: String,
    pub revision: u64,
    pub state: ApprovalState,
    pub repository: String,
    pub flow: String,
    pub title: String,
    pub target_branch: String,
    pub updated_at_ms: i64,
}

fn to_companion_approval(approval: CoreApproval) -> Result<CompanionApproval, CompanionError> {
    Ok(CompanionApproval {
        execution: approval.execution,
        revision: approval.revision,
        state: to_approval_state(approval.state)?,
        repository: approval.repository,
        flow: approval.flow,
        title: approval.title,
        target_branch: approval.target_branch,
        updated_at_ms: approval.updated_at_ms,
    })
}

#[derive(uniffi::Record)]
pub struct CompanionToolCall {
    pub call_id: String,
    pub repository: String,
    pub run_id: String,
    pub run_title: Option<String>,
    pub fence: u64,
    pub sequence: u64,
    pub tool: String,
    pub argument_sha256: String,
    pub arguments: String,
    pub hidden_characters: u64,
    pub asked_at_ms: i64,
    pub deadline_ms: i64,
}

impl From<CoreToolCall> for CompanionToolCall {
    fn from(call: CoreToolCall) -> Self {
        Self {
            call_id: call.call_id,
            repository: call.repository,
            run_id: call.run_id.to_hex(),
            run_title: call.run_title,
            fence: call.fence,
            sequence: call.sequence,
            tool: call.tool.wire_name().to_owned(),
            argument_sha256: call.argument_sha256,
            arguments: call.arguments,
            hidden_characters: call.hidden_characters as u64,
            asked_at_ms: call.asked_at_ms,
            deadline_ms: call.deadline_ms,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum ReviewState {
    Open,
    Merged,
    Closed,
    Locked,
}

impl From<CoreReviewState> for ReviewState {
    fn from(state: CoreReviewState) -> Self {
        match state {
            CoreReviewState::Open => Self::Open,
            CoreReviewState::Merged => Self::Merged,
            CoreReviewState::Closed => Self::Closed,
            CoreReviewState::Locked => Self::Locked,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

impl From<CoreReviewDecision> for ReviewDecision {
    fn from(decision: CoreReviewDecision) -> Self {
        match decision {
            CoreReviewDecision::Approved => Self::Approved,
            CoreReviewDecision::ChangesRequested => Self::ChangesRequested,
            CoreReviewDecision::ReviewRequired => Self::ReviewRequired,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionReview {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub state: ReviewState,
    pub decision: Option<ReviewDecision>,
    pub updated_at_seconds: Option<i64>,
}

impl From<CoreReview> for CompanionReview {
    fn from(review: CoreReview) -> Self {
        Self {
            number: review.number,
            title: review.title,
            author: review.author,
            state: review.state.into(),
            decision: review.decision.map(ReviewDecision::from),
            updated_at_seconds: review.updated_at,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
}

impl From<CoreFileChange> for FileChange {
    fn from(kind: CoreFileChange) -> Self {
        match kind {
            CoreFileChange::Added => Self::Added,
            CoreFileChange::Modified => Self::Modified,
            CoreFileChange::Deleted => Self::Deleted,
            CoreFileChange::Renamed => Self::Renamed,
            CoreFileChange::Copied => Self::Copied,
            CoreFileChange::TypeChanged => Self::TypeChanged,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionReviewFile {
    pub key: String,
    pub path: String,
    pub kind: FileChange,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

impl From<CoreReviewFile> for CompanionReviewFile {
    fn from(file: CoreReviewFile) -> Self {
        Self {
            key: file.key,
            path: file.path,
            kind: file.kind.into(),
            additions: file.additions,
            deletions: file.deletions,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionReviewComment {
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub thread: Option<String>,
    pub resolved: Option<bool>,
    pub created_at: String,
    pub id: Option<String>,
    pub can_reply: bool,
    pub can_resolve: bool,
    pub can_edit: bool,
    pub can_delete: bool,
}

impl From<CoreReviewComment> for CompanionReviewComment {
    fn from(comment: CoreReviewComment) -> Self {
        Self {
            author: comment.author,
            body: comment.body,
            path: comment.path,
            line: comment.line,
            thread: comment.thread,
            resolved: comment.resolved,
            created_at: comment.created_at,
            id: comment.id,
            can_reply: comment.can_reply,
            can_resolve: comment.can_resolve,
            can_edit: comment.can_edit,
            can_delete: comment.can_delete,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionReviewSummary {
    pub review: CompanionReview,
    pub head: String,
    pub file_count: u64,
    pub files: Vec<CompanionReviewFile>,
    pub comment_count: u64,
    pub comments: Vec<CompanionReviewComment>,
    pub description: Option<String>,
    pub files_loading: bool,
    pub writing: Option<CompanionWriting>,
}

impl From<CoreReviewSummary> for CompanionReviewSummary {
    fn from(summary: CoreReviewSummary) -> Self {
        Self {
            review: summary.review.into(),
            head: summary.head,
            file_count: summary.file_count as u64,
            files: summary.files.into_iter().map(CompanionReviewFile::from).collect(),
            comment_count: summary.comment_count as u64,
            comments: summary.comments.into_iter().map(CompanionReviewComment::from).collect(),
            description: summary.description,
            files_loading: summary.files_loading,
            writing: summary.writing.map(CompanionWriting::from),
        }
    }
}

#[derive(uniffi::Enum)]
pub enum DiffContent {
    Text,
    Binary,
    Unchanged,
    Omitted,
}

impl From<CoreDiffContent> for DiffContent {
    fn from(content: CoreDiffContent) -> Self {
        match content {
            CoreDiffContent::Text => Self::Text,
            CoreDiffContent::Binary => Self::Binary,
            CoreDiffContent::Unchanged => Self::Unchanged,
            CoreDiffContent::Omitted => Self::Omitted,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum DiffLineKind {
    Hunk,
    Context,
    Addition,
    Deletion,
}

impl From<CoreDiffLineKind> for DiffLineKind {
    fn from(kind: CoreDiffLineKind) -> Self {
        match kind {
            CoreDiffLineKind::Hunk => Self::Hunk,
            CoreDiffLineKind::Context => Self::Context,
            CoreDiffLineKind::Addition => Self::Addition,
            CoreDiffLineKind::Deletion => Self::Deletion,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionDiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
    pub cut: bool,
}

impl From<CoreDiffLine> for CompanionDiffLine {
    fn from(line: CoreDiffLine) -> Self {
        Self {
            kind: line.kind.into(),
            old_line: line.old,
            new_line: line.new,
            text: line.text,
            cut: line.cut,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionFileComment {
    pub comment: CompanionReviewComment,
    pub old_side: bool,
}

impl From<CoreFileComment> for CompanionFileComment {
    fn from(shown: CoreFileComment) -> Self {
        Self { comment: shown.comment.into(), old_side: shown.old_side }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionFileDiff {
    pub path: String,
    pub previous_path: Option<String>,
    pub kind: FileChange,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub content: DiffContent,
    pub lines: Vec<CompanionDiffLine>,
    pub next: Option<u64>,
    pub comments: Vec<CompanionFileComment>,
}

impl From<CoreFileDiff> for CompanionFileDiff {
    fn from(file: CoreFileDiff) -> Self {
        Self {
            path: file.path,
            previous_path: file.previous_path,
            kind: file.kind.into(),
            additions: file.additions,
            deletions: file.deletions,
            content: file.content.into(),
            lines: file.lines.into_iter().map(CompanionDiffLine::from).collect(),
            next: file.next,
            comments: file.comments.into_iter().map(CompanionFileComment::from).collect(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionHistoryCursor {
    pub tip: String,
    pub snapshot: String,
    pub position: String,
}

#[derive(uniffi::Record)]
pub struct CompanionCommit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub at_seconds: Option<i64>,
    pub names: Vec<String>,
    pub name_count: u64,
}

impl From<CoreCommit> for CompanionCommit {
    fn from(commit: CoreCommit) -> Self {
        Self {
            id: commit.id,
            subject: commit.subject,
            author: commit.author,
            at_seconds: commit.at_seconds,
            names: commit.names,
            name_count: commit.name_count as u64,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionHistory {
    pub branch: Option<String>,
    pub commits: Vec<CompanionCommit>,
    pub next: Option<CompanionHistoryCursor>,
    pub cut: bool,
}

impl From<CoreHistory> for CompanionHistory {
    fn from(history: CoreHistory) -> Self {
        Self {
            branch: history.branch,
            cut: history.cut,
            commits: history.commits.into_iter().map(CompanionCommit::from).collect(),
            next: history.next.map(|next| CompanionHistoryCursor {
                tip: next.tip,
                snapshot: next.snapshot,
                position: next.position,
            }),
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionChanges {
    pub commit: CompanionCommit,
    pub message: String,
    pub files: Vec<CompanionReviewFile>,
    pub file_count: u64,
}

impl From<CoreChanges> for CompanionChanges {
    fn from(changes: CoreChanges) -> Self {
        Self {
            commit: changes.commit.into(),
            message: changes.message,
            files: changes.files.into_iter().map(CompanionReviewFile::from).collect(),
            file_count: changes.file_count as u64,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionBranch {
    pub reference: String,
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub upstream: Option<String>,
    pub worktree: Option<String>,
}

impl From<CoreBranch> for CompanionBranch {
    fn from(branch: CoreBranch) -> Self {
        Self {
            reference: branch.reference,
            name: branch.name,
            remote: branch.remote,
            current: branch.current,
            ahead: branch.ahead,
            behind: branch.behind,
            upstream: branch.upstream,
            worktree: branch.worktree,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionWorktreeList {
    pub worktrees: Vec<CompanionWorktree>,
    pub count: u64,
}

#[derive(uniffi::Record)]
pub struct CompanionApprovalList {
    pub approvals: Vec<CompanionApproval>,
    pub count: u64,
}

#[derive(uniffi::Record)]
pub struct CompanionActionList {
    pub actions: Vec<CompanionActionRecord>,
    pub count: u64,
}

#[derive(uniffi::Record)]
pub struct CompanionReviewList {
    pub reviews: Vec<CompanionReview>,
    pub count: u64,
}

#[derive(uniffi::Record)]
pub struct CompanionRefs {
    pub branches: Vec<CompanionBranch>,
    pub branch_count: u64,
    pub tags: Vec<String>,
    pub tag_count: u64,
    pub tags_more: bool,
}

impl From<CoreRefs> for CompanionRefs {
    fn from(refs: CoreRefs) -> Self {
        Self {
            branches: refs.branches.into_iter().map(CompanionBranch::from).collect(),
            branch_count: refs.branch_count as u64,
            tags: refs.tags,
            tag_count: refs.tag_count as u64,
            tags_more: refs.tags_more,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionStashes {
    pub stashes: Vec<CompanionCommit>,
    pub count: u64,
}

impl From<CoreStashes> for CompanionStashes {
    fn from(stashes: CoreStashes) -> Self {
        Self {
            stashes: stashes.stashes.into_iter().map(CompanionCommit::from).collect(),
            count: stashes.count as u64,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionAnchor {
    pub path: String,
    pub old_side: bool,
    pub line: u32,
    pub start: Option<u32>,
}

impl From<CoreAnchor> for CompanionAnchor {
    fn from(anchor: CoreAnchor) -> Self {
        Self {
            path: anchor.path,
            old_side: anchor.old_side,
            line: anchor.line,
            start: anchor.start,
        }
    }
}

fn to_core_anchor(anchor: CompanionAnchor) -> CoreAnchor {
    CoreAnchor {
        path: anchor.path,
        old_side: anchor.old_side,
        line: anchor.line,
        start: anchor.start,
    }
}

#[derive(uniffi::Record)]
pub struct CompanionDraftComment {
    pub id: String,
    pub anchor: CompanionAnchor,
    pub body: String,
    pub editable: bool,
    pub outdated: bool,
    pub cut: bool,
}

#[derive(uniffi::Record)]
pub struct CompanionDraft {
    pub revision: String,
    pub head: String,
    pub locked: bool,
    pub comment_count: u64,
    pub comments: Vec<CompanionDraftComment>,
}

#[derive(uniffi::Record)]
pub struct CompanionWriting {
    pub comment_now: bool,
    pub draft: Option<CompanionDraft>,
}

impl From<CoreWriting> for CompanionWriting {
    fn from(writing: CoreWriting) -> Self {
        let draft = writing.draft.map(|draft| CompanionDraft {
            revision: draft.revision,
            head: draft.head,
            locked: draft.locked,
            comment_count: draft.comment_count as u64,
            comments: draft
                .comments
                .into_iter()
                .map(|comment| CompanionDraftComment {
                    id: comment.id,
                    anchor: comment.anchor.into(),
                    body: comment.body,
                    editable: comment.editable,
                    outdated: comment.outdated,
                    cut: comment.cut,
                })
                .collect(),
        });
        Self { comment_now: writing.comment_now, draft }
    }
}

#[derive(uniffi::Enum)]
pub enum CompanionVerdict {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(uniffi::Enum)]
pub enum CompanionWrite {
    Reply { thread: String, body: String },
    Resolve { thread: String, resolved: bool },
    Edit { comment: String, body: String },
    Delete { comment: String },
    Comment { anchor: CompanionAnchor, body: String },
    AddDraft { anchor: CompanionAnchor, body: String },
    EditDraft { comment: String, body: String, revision: String },
    RemoveDraft { comment: String, revision: String },
    Submit { verdict: CompanionVerdict, body: String, revision: Option<String>, merge_shown: bool },
}

fn to_core_write(write: CompanionWrite) -> CoreWrite {
    match write {
        CompanionWrite::Reply { thread, body } => CoreWrite::Reply { thread, body },
        CompanionWrite::Resolve { thread, resolved } => CoreWrite::Resolve { thread, resolved },
        CompanionWrite::Edit { comment, body } => CoreWrite::Edit { comment, body },
        CompanionWrite::Delete { comment } => CoreWrite::Delete { comment },
        CompanionWrite::Comment { anchor, body } => {
            CoreWrite::Comment { anchor: to_core_anchor(anchor), body }
        }
        CompanionWrite::AddDraft { anchor, body } => {
            CoreWrite::AddDraft { anchor: to_core_anchor(anchor), body }
        }
        CompanionWrite::EditDraft { comment, body, revision } => {
            CoreWrite::EditDraft { comment, body, revision }
        }
        CompanionWrite::RemoveDraft { comment, revision } => {
            CoreWrite::RemoveDraft { comment, revision }
        }
        CompanionWrite::Submit { verdict, body, revision, merge_shown } => {
            let verdict = match verdict {
                CompanionVerdict::Comment => CoreVerdict::Comment,
                CompanionVerdict::Approve => CoreVerdict::Approve,
                CompanionVerdict::RequestChanges => CoreVerdict::RequestChanges,
            };
            CoreWrite::Submit { verdict, body, revision, merge_shown }
        }
    }
}

#[derive(uniffi::Enum, Clone, Copy)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl From<CoreMergeMethod> for MergeMethod {
    fn from(method: CoreMergeMethod) -> Self {
        match method {
            CoreMergeMethod::Merge => Self::Merge,
            CoreMergeMethod::Squash => Self::Squash,
            CoreMergeMethod::Rebase => Self::Rebase,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum CompanionChange {
    RerunFailed,
    SetDraft { draft: bool },
    AddReviewer { login: String },
    RemoveReviewer { login: String },
    AddLabel { label: String },
    RemoveLabel { label: String },
    Merge { method: MergeMethod, target_branch: String },
    SetText { title: String, body: String, stamp: String },
}

fn to_core_change(change: CompanionChange) -> CoreChange {
    match change {
        CompanionChange::RerunFailed => CoreChange::RerunFailed,
        CompanionChange::SetDraft { draft } => CoreChange::SetDraft { draft },
        CompanionChange::AddReviewer { login } => CoreChange::AddReviewer { login },
        CompanionChange::RemoveReviewer { login } => CoreChange::RemoveReviewer { login },
        CompanionChange::AddLabel { label } => CoreChange::AddLabel { label },
        CompanionChange::RemoveLabel { label } => CoreChange::RemoveLabel { label },
        CompanionChange::SetText { title, body, stamp } => {
            CoreChange::SetText { title, body, stamp }
        }
        CompanionChange::Merge { method, target_branch } => {
            let method = match method {
                MergeMethod::Merge => CoreMergeMethod::Merge,
                MergeMethod::Squash => CoreMergeMethod::Squash,
                MergeMethod::Rebase => CoreMergeMethod::Rebase,
            };
            CoreChange::Merge { method, target_branch }
        }
    }
}

#[derive(uniffi::Enum)]
pub enum CheckState {
    Passed,
    Failed,
    Cancelled,
    Neutral,
    Running,
    Pending,
    Unknown,
}

impl From<CoreCheckOutcome> for CheckState {
    fn from(outcome: CoreCheckOutcome) -> Self {
        match outcome {
            CoreCheckOutcome::Passed => Self::Passed,
            CoreCheckOutcome::Failed => Self::Failed,
            CoreCheckOutcome::Cancelled => Self::Cancelled,
            CoreCheckOutcome::Neutral => Self::Neutral,
            CoreCheckOutcome::Running => Self::Running,
            CoreCheckOutcome::Pending => Self::Pending,
            CoreCheckOutcome::Unknown => Self::Unknown,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionCheck {
    pub name: String,
    pub state: CheckState,
    pub seconds: Option<u64>,
    pub log: Option<String>,
}

#[derive(uniffi::Enum)]
pub enum MergeBlocker {
    NotOpen,
    Draft,
    HeadChanged,
    FilesNotLoaded,
    ChecksNotGreen,
    Provider,
}

impl From<CoreMergeBlocker> for MergeBlocker {
    fn from(blocker: CoreMergeBlocker) -> Self {
        match blocker {
            CoreMergeBlocker::NotOpen => Self::NotOpen,
            CoreMergeBlocker::Draft => Self::Draft,
            CoreMergeBlocker::HeadChanged => Self::HeadChanged,
            CoreMergeBlocker::FilesNotLoaded => Self::FilesNotLoaded,
            CoreMergeBlocker::ChecksNotGreen => Self::ChecksNotGreen,
            CoreMergeBlocker::Provider => Self::Provider,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionPullRequest {
    pub head: String,
    pub state: ReviewState,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub auto_merge: bool,
    pub may_manage: bool,
    pub may_merge: bool,
    pub can_rerun: bool,
    pub checks_green: bool,
    pub check_count: u64,
    pub checks: Vec<CompanionCheck>,
    pub reviewers: Vec<String>,
    pub reviewer_count: u64,
    pub labels: Vec<String>,
    pub label_count: u64,
    pub merge_methods: Vec<MergeMethod>,
    pub merge_blocker: Option<MergeBlocker>,
    pub text: Option<CompanionPullText>,
}

#[derive(uniffi::Enum)]
pub enum CompanionPullText {
    Whole { title: String, body: String, stamp: String },
    OnComputer,
}

impl From<CorePullText> for CompanionPullText {
    fn from(text: CorePullText) -> Self {
        match text {
            CorePullText::Whole { title, body, stamp } => Self::Whole { title, body, stamp },
            CorePullText::OnComputer => Self::OnComputer,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionPullBranches {
    pub names: Vec<String>,
    pub default_target: Option<String>,
    pub may_create: bool,
    pub cut: bool,
}

impl From<CorePullBranches> for CompanionPullBranches {
    fn from(branches: CorePullBranches) -> Self {
        let CorePullBranches { names, default_target, may_create, cut } = branches;
        Self { names, default_target, may_create, cut }
    }
}

impl From<CorePullRequest> for CompanionPullRequest {
    fn from(pull_request: CorePullRequest) -> Self {
        Self {
            head: pull_request.head,
            state: pull_request.state.into(),
            draft: pull_request.draft,
            source_branch: pull_request.source_branch,
            target_branch: pull_request.target_branch,
            auto_merge: pull_request.auto_merge,
            may_manage: pull_request.may_manage,
            may_merge: pull_request.may_merge,
            can_rerun: pull_request.can_rerun,
            checks_green: pull_request.checks_green,
            check_count: pull_request.check_count as u64,
            checks: pull_request
                .checks
                .into_iter()
                .map(|check| CompanionCheck {
                    name: check.name,
                    state: check.state.into(),
                    seconds: check.seconds,
                    log: check.log,
                })
                .collect(),
            reviewers: pull_request.reviewers,
            reviewer_count: pull_request.reviewer_count as u64,
            labels: pull_request.labels,
            label_count: pull_request.label_count as u64,
            merge_methods: pull_request.merge_methods.into_iter().map(MergeMethod::from).collect(),
            merge_blocker: pull_request.merge_blocker.map(MergeBlocker::from),
            text: pull_request.text.map(CompanionPullText::from),
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionJobLog {
    pub lines: Vec<String>,
    pub missing_before: bool,
    pub missing_after: bool,
}

#[derive(uniffi::Record)]
pub struct ReviewerCandidate {
    pub login: String,
    pub name: Option<String>,
}

#[derive(uniffi::Enum)]
pub enum InboxReason {
    ReviewRequested,
    Authored,
}

#[derive(uniffi::Record)]
pub struct CompanionInboxItem {
    pub repository: Option<String>,
    pub repository_name: String,
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub reason: InboxReason,
    pub draft: bool,
    pub failing_checks: Option<u64>,
    pub updated_at_seconds: Option<i64>,
    pub stored: bool,
}

impl From<CoreInboxItem> for CompanionInboxItem {
    fn from(item: CoreInboxItem) -> Self {
        Self {
            repository: item.repository,
            repository_name: item.repository_name,
            number: item.number,
            title: item.title,
            author: item.author,
            reason: match item.reason {
                CoreInboxReason::ReviewRequested => InboxReason::ReviewRequested,
                CoreInboxReason::Authored => InboxReason::Authored,
            },
            draft: item.draft,
            failing_checks: item.failing_checks,
            updated_at_seconds: item.updated_at_seconds,
            stored: item.stored,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionInbox {
    pub items: Vec<CompanionInboxItem>,
    pub total: u64,
    pub next: Option<u32>,
    pub never_loaded: bool,
    pub problem: bool,
}

impl From<CoreInbox> for CompanionInbox {
    fn from(inbox: CoreInbox) -> Self {
        Self {
            items: inbox.items.into_iter().map(CompanionInboxItem::from).collect(),
            total: inbox.total as u64,
            next: inbox.next,
            never_loaded: inbox.never_loaded,
            problem: inbox.problem,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum RepositoryState {
    Loading,
    Ready,
    Stale,
    Unavailable,
}

#[derive(uniffi::Record)]
pub struct CompanionDashboardRow {
    pub repository: String,
    pub name: String,
    pub state: RepositoryState,
    pub branch: Option<String>,
    pub changed: u64,
    pub conflicted: u64,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub failing_checks: u64,
    pub waiting_reviews: u64,
}

impl From<CoreDashboardRow> for CompanionDashboardRow {
    fn from(row: CoreDashboardRow) -> Self {
        Self {
            repository: row.repository,
            name: row.name,
            state: match row.state {
                CoreRepositoryState::Loading => RepositoryState::Loading,
                CoreRepositoryState::Ready => RepositoryState::Ready,
                CoreRepositoryState::Stale => RepositoryState::Stale,
                CoreRepositoryState::Unavailable => RepositoryState::Unavailable,
            },
            branch: row.branch,
            changed: row.changed as u64,
            conflicted: row.conflicted as u64,
            ahead: row.ahead,
            behind: row.behind,
            failing_checks: row.failing_checks as u64,
            waiting_reviews: row.waiting_reviews as u64,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionDashboard {
    pub repositories: Vec<CompanionDashboardRow>,
    pub more: bool,
}

impl From<CoreDashboard> for CompanionDashboard {
    fn from(dashboard: CoreDashboard) -> Self {
        let rows = dashboard.repositories.into_iter().map(CompanionDashboardRow::from);
        Self { repositories: rows.collect(), more: dashboard.more }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionIssueQuery {
    pub repository: String,
    pub closed: bool,
    pub mine: bool,
    pub search: String,
    pub from: u32,
    pub refresh: bool,
}

impl From<CompanionIssueQuery> for CoreIssueQuery {
    fn from(query: CompanionIssueQuery) -> Self {
        Self {
            repository: query.repository,
            closed: query.closed,
            mine: query.mine,
            search: query.search,
            from: query.from,
            refresh: query.refresh,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionIssueRow {
    pub tracker: Option<String>,
    pub key: String,
    pub title: String,
    pub open: bool,
    pub state: Option<String>,
    pub assignees: Vec<String>,
    pub updated_at_seconds: Option<i64>,
}

impl From<CoreIssueRow> for CompanionIssueRow {
    fn from(row: CoreIssueRow) -> Self {
        Self {
            tracker: row.tracker,
            key: row.key,
            title: row.title,
            open: row.open,
            state: row.state,
            assignees: row.assignees,
            updated_at_seconds: row.updated_at_seconds,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionIssueList {
    pub issues: Vec<CompanionIssueRow>,
    pub total: u64,
    pub next: Option<u32>,
    pub more_at_source: bool,
    pub never_loaded: bool,
    pub offers_closed: bool,
    pub problem: bool,
}

impl From<CoreIssueList> for CompanionIssueList {
    fn from(list: CoreIssueList) -> Self {
        Self {
            issues: list.issues.into_iter().map(CompanionIssueRow::from).collect(),
            total: list.total as u64,
            next: list.next,
            more_at_source: list.more_at_source,
            never_loaded: list.never_loaded,
            offers_closed: list.offers_closed,
            problem: list.problem,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionIssueComment {
    pub author: Option<String>,
    pub body: String,
    pub at_seconds: i64,
}

#[derive(uniffi::Record)]
pub struct CompanionIssueMove {
    pub id: String,
    pub name: String,
}

#[derive(uniffi::Record)]
pub struct CompanionIssue {
    pub row: CompanionIssueRow,
    pub author: Option<String>,
    pub description: Option<String>,
    pub comments: Vec<CompanionIssueComment>,
    pub missing_comments: bool,
    pub can_comment: bool,
    pub moves: Vec<CompanionIssueMove>,
    pub move_count: u64,
}

impl From<CoreIssue> for CompanionIssue {
    fn from(issue: CoreIssue) -> Self {
        Self {
            row: issue.row.into(),
            author: issue.author,
            description: issue.description,
            comments: issue
                .comments
                .into_iter()
                .map(|comment| CompanionIssueComment {
                    author: comment.author,
                    body: comment.body,
                    at_seconds: comment.at_seconds,
                })
                .collect(),
            missing_comments: issue.missing_comments,
            can_comment: issue.can_comment,
            moves: issue
                .moves
                .into_iter()
                .map(|offered| CompanionIssueMove { id: offered.id, name: offered.name })
                .collect(),
            move_count: issue.move_count as u64,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum CompanionIssueChange {
    Comment { body: String },
    Move { id: String },
}

#[derive(uniffi::Enum)]
pub enum CompanionAction {
    Decide {
        execution: String,
        revision: u64,
        approve: bool,
    },
    CancelRun {
        run_id: String,
        revision: u64,
    },
    TriggerAgentStep {
        run_id: String,
        revision: u64,
        text: String,
    },
    DecideToolCall {
        call_id: String,
        argument_sha256: String,
        approve: bool,
    },
    Review {
        repository: String,
        number: u64,
        head: String,
        write: CompanionWrite,
    },
    NewPullRequest {
        repository: String,
        source: String,
        target: String,
        title: String,
        body: String,
        draft: bool,
    },
    PullRequest {
        repository: String,
        number: u64,
        head: String,
        change: CompanionChange,
    },
    Issue {
        repository: String,
        tracker: Option<String>,
        key: String,
        change: CompanionIssueChange,
    },
    Repository {
        repository: String,
        head: Option<String>,
        branch: Option<String>,
        work: CompanionRepositoryWork,
    },
    Agent {
        repository: String,
        work: CompanionAgentWork,
    },
}

#[derive(uniffi::Enum)]
pub enum CompanionAgentWork {
    StartRun { task: CompanionAgentTask, account: Option<String> },
    StartFlow { task: CompanionAgentTask, flow: String, version: u32 },
    PauseRun { run_id: String, revision: u64 },
    ResumeRun { run_id: String, revision: u64 },
    StopFlow { execution: String, revision: u64 },
    ResumeFlow { execution: String, revision: u64 },
}

#[derive(uniffi::Record)]
pub struct CompanionAgentTask {
    pub title: String,
    pub instructions: String,
    pub branch: String,
    pub branch_head: String,
    pub stamp: String,
}

#[derive(uniffi::Enum)]
pub enum CompanionAgentPlace {
    NotAllowed,
    NotChosen,
    Computer,
    MicroVm,
}

#[derive(uniffi::Record)]
pub struct CompanionAgentOptions {
    pub place: CompanionAgentPlace,
    pub ready: bool,
    pub accounts: Vec<CompanionAgentAccount>,
    pub automatic_paid_by_key: bool,
    pub branches: Vec<CompanionAgentBranch>,
    pub branch_count: u64,
    pub flows: Vec<CompanionAgentFlow>,
    pub flow_count: u64,
    pub executions: Vec<CompanionFlowExecution>,
    pub execution_count: u64,
    pub stamp: String,
}

#[derive(uniffi::Record)]
pub struct CompanionAgentAccount {
    pub key: String,
    pub name: String,
    pub paid_by_key: bool,
}

#[derive(uniffi::Record)]
pub struct CompanionAgentBranch {
    pub name: String,
    pub head: String,
    pub current: bool,
}

#[derive(uniffi::Record)]
pub struct CompanionAgentFlow {
    pub id: String,
    pub name: String,
    pub version: u32,
    pub on_computer: bool,
    pub paid_by_key: bool,
}

#[derive(uniffi::Record)]
pub struct CompanionFlowExecution {
    pub execution: String,
    pub revision: u64,
    pub interrupted: bool,
    pub flow: String,
    pub title: String,
}

impl From<CoreAgentOptions> for CompanionAgentOptions {
    fn from(options: CoreAgentOptions) -> Self {
        Self {
            place: match options.place {
                CoreAgentPlace::NotAllowed => CompanionAgentPlace::NotAllowed,
                CoreAgentPlace::NotChosen => CompanionAgentPlace::NotChosen,
                CoreAgentPlace::Computer => CompanionAgentPlace::Computer,
                CoreAgentPlace::MicroVm => CompanionAgentPlace::MicroVm,
            },
            ready: options.ready,
            accounts: options
                .accounts
                .into_iter()
                .map(|account| CompanionAgentAccount {
                    key: account.key,
                    name: account.name,
                    paid_by_key: account.paid_by_key,
                })
                .collect(),
            automatic_paid_by_key: options.automatic_paid_by_key,
            branches: options
                .branches
                .into_iter()
                .map(|branch| CompanionAgentBranch {
                    name: branch.name,
                    head: branch.head,
                    current: branch.current,
                })
                .collect(),
            branch_count: options.branch_count as u64,
            flows: options
                .flows
                .into_iter()
                .map(|flow| CompanionAgentFlow {
                    id: flow.id,
                    name: flow.name,
                    version: flow.version,
                    on_computer: flow.on_computer,
                    paid_by_key: flow.paid_by_key,
                })
                .collect(),
            flow_count: options.flow_count as u64,
            execution_count: options.execution_count as u64,
            executions: options
                .executions
                .into_iter()
                .map(|execution| CompanionFlowExecution {
                    execution: execution.execution,
                    revision: execution.revision,
                    interrupted: execution.interrupted,
                    flow: execution.flow,
                    title: execution.title,
                })
                .collect(),
            stamp: options.stamp,
        }
    }
}

fn to_core_agent_work(work: CompanionAgentWork) -> Result<CoreAgentWork, CompanionError> {
    let task = |task: CompanionAgentTask| CoreAgentTask {
        title: task.title,
        instructions: task.instructions,
        branch: task.branch,
        branch_head: task.branch_head,
        stamp: task.stamp,
    };
    Ok(match work {
        CompanionAgentWork::StartRun { task: written, account } => {
            CoreAgentWork::StartRun { task: task(written), account }
        }
        CompanionAgentWork::StartFlow { task: written, flow, version } => {
            CoreAgentWork::StartFlow { task: task(written), flow, version }
        }
        CompanionAgentWork::PauseRun { run_id, revision } => {
            CoreAgentWork::PauseRun { run_id: to_run_id(run_id)?, revision }
        }
        CompanionAgentWork::ResumeRun { run_id, revision } => {
            CoreAgentWork::ResumeRun { run_id: to_run_id(run_id)?, revision }
        }
        CompanionAgentWork::StopFlow { execution, revision } => {
            CoreAgentWork::StopFlow { execution, revision }
        }
        CompanionAgentWork::ResumeFlow { execution, revision } => {
            CoreAgentWork::ResumeFlow { execution, revision }
        }
    })
}

#[derive(uniffi::Enum)]
pub enum CompanionRepositoryWork {
    Stage { file: Option<String>, seen: String },
    Unstage { file: Option<String>, seen: String },
    Commit { message: String, seen: String },
    Stash { message: Option<String>, untracked: bool, seen: String },
    ApplyStash { stash: String },
    PopStash { stash: String },
    SwitchBranch { target: String, choice: Option<CompanionSwitchChoice> },
    Fetch,
    Pull,
    Push { publish: bool, seen: String },
    Rewrite { rewrite: CompanionRewrite, stamp: String },
}

#[derive(uniffi::Enum)]
pub enum CompanionRewrite {
    DeleteBranch { reference: String },
    DeleteTag { name: String },
    DeleteStash { stash: String },
    DeleteWorktree { worktree: String },
    Discard { file: Option<String> },
    Rebase { onto: String },
    Restack,
    LeasePush,
}

#[derive(uniffi::Record)]
pub struct CompanionRewritePreview {
    pub stamp: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub name: String,
    pub target: Option<String>,
    pub merged: Option<bool>,
    pub default_branch: bool,
    pub protection_unknown: bool,
    pub count: u64,
    pub more: bool,
    pub files: Vec<String>,
    pub commits: Vec<CompanionRewriteCommit>,
}

#[derive(uniffi::Record)]
pub struct CompanionRewriteCommit {
    pub subject: String,
    pub author: Option<String>,
}

impl From<CoreRewritePreview> for CompanionRewritePreview {
    fn from(preview: CoreRewritePreview) -> Self {
        Self {
            stamp: preview.stamp,
            head: preview.head,
            branch: preview.branch,
            name: preview.name,
            target: preview.target,
            merged: preview.merged,
            default_branch: preview.default_branch,
            protection_unknown: preview.protection_unknown,
            count: preview.count,
            more: preview.more,
            files: preview.files,
            commits: preview
                .commits
                .into_iter()
                .map(|commit| CompanionRewriteCommit {
                    subject: commit.subject,
                    author: commit.author,
                })
                .collect(),
        }
    }
}

fn to_core_rewrite(rewrite: CompanionRewrite) -> CoreRewrite {
    match rewrite {
        CompanionRewrite::DeleteBranch { reference } => CoreRewrite::DeleteBranch { reference },
        CompanionRewrite::DeleteTag { name } => CoreRewrite::DeleteTag { name },
        CompanionRewrite::DeleteStash { stash } => CoreRewrite::DeleteStash { stash },
        CompanionRewrite::DeleteWorktree { worktree } => CoreRewrite::DeleteWorktree { worktree },
        CompanionRewrite::Discard { file } => CoreRewrite::Discard { file },
        CompanionRewrite::Rebase { onto } => CoreRewrite::Rebase { onto },
        CompanionRewrite::Restack => CoreRewrite::Restack,
        CompanionRewrite::LeasePush => CoreRewrite::LeasePush,
    }
}

#[derive(uniffi::Enum, Clone, Copy)]
pub enum CompanionSwitchChoice {
    TakeAlong,
    Stash,
}

fn to_core_work(work: CompanionRepositoryWork) -> CoreRepositoryWork {
    match work {
        CompanionRepositoryWork::Stage { file, seen } => CoreRepositoryWork::Stage { file, seen },
        CompanionRepositoryWork::Unstage { file, seen } => {
            CoreRepositoryWork::Unstage { file, seen }
        }
        CompanionRepositoryWork::Commit { message, seen } => {
            CoreRepositoryWork::Commit { message, seen }
        }
        CompanionRepositoryWork::Stash { message, untracked, seen } => {
            CoreRepositoryWork::Stash { message, untracked, seen }
        }
        CompanionRepositoryWork::ApplyStash { stash } => CoreRepositoryWork::ApplyStash { stash },
        CompanionRepositoryWork::PopStash { stash } => CoreRepositoryWork::PopStash { stash },
        CompanionRepositoryWork::SwitchBranch { target, choice } => {
            let choice = choice.map(|choice| match choice {
                CompanionSwitchChoice::TakeAlong => CoreSwitchChoice::TakeAlong,
                CompanionSwitchChoice::Stash => CoreSwitchChoice::Stash,
            });
            CoreRepositoryWork::SwitchBranch { target, choice }
        }
        CompanionRepositoryWork::Fetch => CoreRepositoryWork::Fetch,
        CompanionRepositoryWork::Pull => CoreRepositoryWork::Pull,
        CompanionRepositoryWork::Push { publish, seen } => {
            CoreRepositoryWork::Push { publish, seen }
        }
        CompanionRepositoryWork::Rewrite { rewrite, stamp } => {
            CoreRepositoryWork::Rewrite { rewrite: to_core_rewrite(rewrite), stamp }
        }
    }
}

#[derive(uniffi::Record)]
pub struct CompanionWorkspace {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub push_target: Option<CompanionPushTarget>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub files: Vec<CompanionWorkFile>,
    pub count: u64,
    pub files_seen: String,
    pub staged_seen: String,
    pub blocker: Option<CompanionWorkBlocker>,
    pub may_change: bool,
    pub may_sync: bool,
    pub may_rewrite: bool,
    pub may_overwrite: bool,
}

#[derive(uniffi::Record)]
pub struct CompanionPushTarget {
    pub remote: String,
    pub branch: String,
    pub seen: String,
}

#[derive(uniffi::Record)]
pub struct CompanionWorkFile {
    pub key: String,
    pub path: String,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflicted: bool,
}

#[derive(uniffi::Enum)]
pub enum CompanionWorkBlocker {
    OperationInProgress,
    DetachedHead,
}

impl From<CoreWorkspace> for CompanionWorkspace {
    fn from(workspace: CoreWorkspace) -> Self {
        Self {
            head: workspace.head,
            branch: workspace.branch,
            upstream: workspace.upstream,
            push_target: workspace.push_target.map(|target| CompanionPushTarget {
                remote: target.remote,
                branch: target.branch,
                seen: target.seen,
            }),
            ahead: workspace.ahead,
            behind: workspace.behind,
            files: workspace.files.into_iter().map(CompanionWorkFile::from).collect(),
            count: workspace.count,
            files_seen: workspace.files_seen,
            staged_seen: workspace.staged_seen,
            may_change: workspace.may_change,
            may_sync: workspace.may_sync,
            may_rewrite: workspace.may_rewrite,
            may_overwrite: workspace.may_overwrite,
            blocker: workspace.blocker.map(|blocker| match blocker {
                CoreWorkBlocker::OperationInProgress => CompanionWorkBlocker::OperationInProgress,
                CoreWorkBlocker::DetachedHead => CompanionWorkBlocker::DetachedHead,
            }),
        }
    }
}

impl From<CoreWorkFile> for CompanionWorkFile {
    fn from(file: CoreWorkFile) -> Self {
        Self {
            key: file.key,
            path: file.path,
            staged: file.staged,
            unstaged: file.unstaged,
            untracked: file.untracked,
            conflicted: file.conflicted,
        }
    }
}

fn to_run_id(run_id: String) -> Result<AgentRunId, CompanionError> {
    AgentRunId::try_from(run_id).map_err(|_| CompanionError::Refused {
        code: CoreError::Companion { reason: CompanionRejection::MalformedRequest }
            .code()
            .to_owned(),
    })
}

fn to_core_action(action: CompanionAction) -> Result<CoreAction, CompanionError> {
    Ok(match action {
        CompanionAction::Decide { execution, revision, approve } => {
            CoreAction::Decide { execution, revision, approve }
        }
        CompanionAction::CancelRun { run_id, revision } => {
            CoreAction::CancelRun { run_id: to_run_id(run_id)?, revision }
        }
        CompanionAction::TriggerAgentStep { run_id, revision, text } => {
            CoreAction::TriggerAgentStep { run_id: to_run_id(run_id)?, revision, text }
        }
        CompanionAction::DecideToolCall { call_id, argument_sha256, approve } => {
            CoreAction::DecideToolCall { call_id, argument_sha256, approve }
        }
        CompanionAction::Review { repository, number, head, write } => {
            let write = to_core_write(write);
            CoreAction::Review(CoreReviewWrite { repository, number, head, write })
        }
        CompanionAction::NewPullRequest { repository, source, target, title, body, draft } => {
            CoreAction::NewPullRequest(CoreNewPullRequest {
                repository,
                source,
                target,
                title,
                body,
                draft,
            })
        }
        CompanionAction::PullRequest { repository, number, head, change } => {
            let change = to_core_change(change);
            CoreAction::PullRequest(CorePullRequestWrite { repository, number, head, change })
        }
        CompanionAction::Issue { repository, tracker, key, change } => {
            let change = match change {
                CompanionIssueChange::Comment { body } => CoreIssueChange::Comment { body },
                CompanionIssueChange::Move { id } => CoreIssueChange::Move { id },
            };
            CoreAction::Issue(CoreIssueWrite { repository, tracker, key, change })
        }
        CompanionAction::Repository { repository, head, branch, work } => {
            let work = to_core_work(work);
            CoreAction::Repository(CoreRepositoryWrite { repository, head, branch, work })
        }
        CompanionAction::Agent { repository, work } => {
            let work = to_core_agent_work(work)?;
            CoreAction::Agent(CoreAgentWrite { repository, work })
        }
    })
}

#[derive(uniffi::Enum)]
pub enum RunEvent {
    Run(CompanionRun),
    Step(CompanionRunStep),
    LiveOutput { text: String },
    Output { text: String },
}

fn to_run_event(event: CoreRunEvent) -> Result<RunEvent, CompanionError> {
    Ok(match event {
        CoreRunEvent::Run(run) => RunEvent::Run(to_companion_run(run)?),
        CoreRunEvent::Step(step) => RunEvent::Step(step.into()),
        CoreRunEvent::LiveOutput(text) => RunEvent::LiveOutput { text },
        CoreRunEvent::Output(text) => RunEvent::Output { text },
    })
}

#[derive(uniffi::Object)]
pub struct CompanionClient {
    core: CoreClient,
}

#[uniffi::export(async_runtime = "tokio")]
impl CompanionClient {
    #[uniffi::constructor]
    pub fn new(phone_key: Vec<u8>, address: ComputerAddress) -> Result<Arc<Self>, CompanionError> {
        let phone_key = Zeroizing::new(phone_key);
        let key: &[u8; 32] =
            phone_key.as_slice().try_into().map_err(|_| CompanionError::InvalidKey)?;
        let host = PairedHost::try_from(address)?;
        let core = CoreClient::new(key, host).map_err(map_error)?;
        Ok(Arc::new(Self { core }))
    }

    pub async fn pair(&self, secret: String, phone_name: String) -> Result<(), CompanionError> {
        self.core.pair(secret, phone_name).await.map_err(map_error)
    }

    pub async fn pairing_answer(&self) -> Result<PairedComputer, CompanionError> {
        self.core.pairing_answer().await.map(PairedComputer::from).map_err(map_error)
    }

    pub fn start(&self) {
        self.core.start();
    }

    pub async fn next_state(&self) -> Option<ConnectionState> {
        self.core.next_state().await.map(ConnectionState::from)
    }

    pub fn network_changed(&self) {
        self.core.network_changed();
    }

    pub fn suspend(&self) {
        self.core.suspend();
    }

    pub fn resume(&self) {
        self.core.resume();
    }

    pub fn close(&self) {
        self.core.close();
    }

    pub async fn next_address(&self) -> Option<CompanionDeviceInfo> {
        self.core.next_address().await.map(CompanionDeviceInfo::from)
    }

    pub async fn repositories(&self) -> Result<Vec<CompanionRepository>, CompanionError> {
        let repositories = self.core.repositories().await.map_err(map_error)?;
        Ok(repositories.into_iter().map(CompanionRepository::from).collect())
    }

    pub async fn status(&self, repository: String) -> Result<CompanionStatus, CompanionError> {
        self.core.status(repository).await.map(CompanionStatus::from).map_err(map_error)
    }

    pub async fn worktrees(
        &self,
        repository: String,
    ) -> Result<CompanionWorktreeList, CompanionError> {
        let (worktrees, count) = self.core.worktrees(repository).await.map_err(map_error)?;
        let worktrees = worktrees.into_iter().map(CompanionWorktree::from).collect();
        Ok(CompanionWorktreeList { worktrees, count: count as u64 })
    }

    pub async fn runs(&self, repository: String) -> Result<CompanionRunList, CompanionError> {
        let listed = self.core.runs(repository).await.map_err(map_error)?;
        let runs = listed.runs.into_iter().map(to_companion_run).collect::<Result<_, _>>()?;
        Ok(CompanionRunList { runs, unknown: listed.unknown })
    }

    pub async fn approvals(&self) -> Result<CompanionApprovalList, CompanionError> {
        let (approvals, count) = self.core.approvals().await.map_err(map_error)?;
        let approvals =
            approvals.into_iter().map(to_companion_approval).collect::<Result<_, _>>()?;
        Ok(CompanionApprovalList { approvals, count: count as u64 })
    }

    pub async fn pending_tool_calls(&self) -> Result<Vec<CompanionToolCall>, CompanionError> {
        let calls = self.core.pending_tool_calls().await.map_err(map_error)?;
        Ok(calls.into_iter().map(CompanionToolCall::from).collect())
    }

    pub async fn reviews(&self, repository: String) -> Result<CompanionReviewList, CompanionError> {
        let (reviews, count) = self.core.reviews(repository).await.map_err(map_error)?;
        let reviews = reviews.into_iter().map(CompanionReview::from).collect();
        Ok(CompanionReviewList { reviews, count: count as u64 })
    }

    pub async fn review_summary(
        &self,
        repository: String,
        number: u64,
    ) -> Result<CompanionReviewSummary, CompanionError> {
        self.core
            .review_summary(repository, number)
            .await
            .map(CompanionReviewSummary::from)
            .map_err(map_error)
    }

    pub async fn review_file(
        &self,
        repository: String,
        number: u64,
        head: String,
        file: String,
        from: u64,
    ) -> Result<CompanionFileDiff, CompanionError> {
        self.core
            .review_file(repository, number, head, file, from)
            .await
            .map(CompanionFileDiff::from)
            .map_err(map_error)
    }

    pub async fn history(
        &self,
        repository: String,
        reference: Option<String>,
        after: Option<CompanionHistoryCursor>,
    ) -> Result<CompanionHistory, CompanionError> {
        let after = after.map(|after| CoreHistoryCursor {
            tip: after.tip,
            snapshot: after.snapshot,
            position: after.position,
        });
        let history = self.core.history(repository, reference, after).await.map_err(map_error)?;
        Ok(history.into())
    }

    pub async fn changes(
        &self,
        repository: String,
        commit: String,
        stash: bool,
    ) -> Result<CompanionChanges, CompanionError> {
        self.core
            .changes(repository, commit, stash)
            .await
            .map(CompanionChanges::from)
            .map_err(map_error)
    }

    pub async fn change_file(
        &self,
        repository: String,
        commit: String,
        stash: bool,
        file: String,
        from: u64,
    ) -> Result<CompanionFileDiff, CompanionError> {
        self.core
            .change_file(repository, commit, stash, file, from)
            .await
            .map(CompanionFileDiff::from)
            .map_err(map_error)
    }

    pub async fn file_history(
        &self,
        repository: String,
        revision: Option<String>,
        file: String,
    ) -> Result<CompanionHistory, CompanionError> {
        self.core
            .file_history(repository, revision, file)
            .await
            .map(CompanionHistory::from)
            .map_err(map_error)
    }

    pub async fn refs(&self, repository: String) -> Result<CompanionRefs, CompanionError> {
        self.core.refs(repository).await.map(CompanionRefs::from).map_err(map_error)
    }

    pub async fn workspace(
        &self,
        repository: String,
    ) -> Result<CompanionWorkspace, CompanionError> {
        self.core.workspace(repository).await.map(CompanionWorkspace::from).map_err(map_error)
    }

    pub async fn rewrite_preview(
        &self,
        repository: String,
        rewrite: CompanionRewrite,
    ) -> Result<CompanionRewritePreview, CompanionError> {
        let rewrite = to_core_rewrite(rewrite);
        let preview = self.core.rewrite_preview(repository, rewrite).await;
        preview.map(CompanionRewritePreview::from).map_err(map_error)
    }

    pub async fn agent_options(
        &self,
        repository: String,
        executions_only: bool,
    ) -> Result<CompanionAgentOptions, CompanionError> {
        let options = self.core.agent_options(repository, executions_only).await;
        options.map(CompanionAgentOptions::from).map_err(map_error)
    }

    pub async fn stashes(&self, repository: String) -> Result<CompanionStashes, CompanionError> {
        self.core.stashes(repository).await.map(CompanionStashes::from).map_err(map_error)
    }

    pub async fn pull_request(
        &self,
        repository: String,
        number: u64,
    ) -> Result<CompanionPullRequest, CompanionError> {
        self.core
            .pull_request(repository, number)
            .await
            .map(CompanionPullRequest::from)
            .map_err(map_error)
    }

    pub async fn pull_request_branches(
        &self,
        repository: String,
    ) -> Result<CompanionPullBranches, CompanionError> {
        self.core
            .pull_request_branches(repository)
            .await
            .map(CompanionPullBranches::from)
            .map_err(map_error)
    }

    pub async fn job_log(
        &self,
        repository: String,
        check: String,
    ) -> Result<CompanionJobLog, CompanionError> {
        let log = self.core.job_log(repository, check).await.map_err(map_error)?;
        Ok(CompanionJobLog {
            lines: log.lines,
            missing_before: log.missing_before,
            missing_after: log.missing_after,
        })
    }

    pub async fn reviewer_candidates(
        &self,
        repository: String,
        query: String,
    ) -> Result<Vec<ReviewerCandidate>, CompanionError> {
        let found = self.core.reviewer_candidates(repository, query).await.map_err(map_error)?;
        Ok(found
            .into_iter()
            .map(|candidate| ReviewerCandidate { login: candidate.login, name: candidate.name })
            .collect())
    }

    pub async fn inbox(&self, from: u32, refresh: bool) -> Result<CompanionInbox, CompanionError> {
        self.core.inbox(from, refresh).await.map(CompanionInbox::from).map_err(map_error)
    }

    pub async fn dashboard(&self, refresh: bool) -> Result<CompanionDashboard, CompanionError> {
        self.core.dashboard(refresh).await.map(CompanionDashboard::from).map_err(map_error)
    }

    pub async fn issues(
        &self,
        query: CompanionIssueQuery,
    ) -> Result<CompanionIssueList, CompanionError> {
        self.core.issues(query.into()).await.map(CompanionIssueList::from).map_err(map_error)
    }

    pub async fn issue(
        &self,
        repository: String,
        tracker: Option<String>,
        key: String,
    ) -> Result<CompanionIssue, CompanionError> {
        let issue = self.core.issue(repository, tracker, key).await.map_err(map_error)?;
        Ok(CompanionIssue::from(issue))
    }

    pub async fn actions(&self) -> Result<CompanionActionList, CompanionError> {
        let (actions, count) = self.core.actions().await.map_err(map_error)?;
        let actions = actions.into_iter().map(CompanionActionRecord::from).collect();
        Ok(CompanionActionList { actions, count: count as u64 })
    }

    pub async fn act(&self, sequence: u64, action: CompanionAction) -> Result<(), CompanionError> {
        let action = to_core_action(action)?;
        self.core.act(sequence, action).await.map_err(map_error)
    }

    pub async fn watch_run(&self, run_id: String) -> Result<u64, CompanionError> {
        let run_id = to_run_id(run_id)?;
        self.core.watch_run(run_id).await.map_err(map_error)
    }

    pub async fn next_run_event(&self, watch: u64) -> Result<Option<RunEvent>, CompanionError> {
        let event = self.core.next_run_event(watch).await.map_err(map_error)?;
        event.map(to_run_event).transpose()
    }

    pub fn end_watch(&self, watch: u64) {
        self.core.end_watch(watch);
    }
}
