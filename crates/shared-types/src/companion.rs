use std::collections::BTreeSet;
use std::fmt;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use shared_errors::{CompanionRejection, Error, Result};
use url::Url;

use crate::agent_runtime::{AgentRunId, RunKind, RunState, RunStepKind, RunStepState};
use crate::agent_tooling::{GitVaneTool, ToolApprovalScope};
use crate::flow::FlowExecutionState;
use crate::pr_query::PrQueryState;
use crate::{DiffFileStatus, PrReviewDecision};

pub const MAX_COMPANION_TEXT_CHARACTERS: usize = 200;
const PAIRING_URL: &str = "gitvane://pair";
const PAIRING_VERSION: &str = "1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionCapability {
    DecideApprovals,
    CancelRuns,
    SteerRuns,
    SubmitReviews,
    ApproveTools,
    ReadToolOutput,
}

impl CompanionCapability {
    pub const ALL: [Self; 6] = [
        Self::DecideApprovals,
        Self::CancelRuns,
        Self::SteerRuns,
        Self::SubmitReviews,
        Self::ApproveTools,
        Self::ReadToolOutput,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDevice {
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    pub paired_at_ms: i64,
    pub last_active_ms: Option<i64>,
    pub capabilities: BTreeSet<CompanionCapability>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionRequest {
    Pair { secret: String, name: String },
    Repositories,
    Status { repository: String },
    Worktrees { repository: String },
    Runs { repository: String },
    Reviews { repository: String },
    ReviewSummary { repository: String, number: u64 },
    Approvals,
    WatchRun { run_id: AgentRunId },
    ToolGate { run_id: AgentRunId },
    Actions,
    Act { sequence: u64, action: CompanionAction },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionAction {
    Decide { execution: String, revision: u64, approve: bool },
    CancelRun { run_id: AgentRunId, revision: u64 },
    TriggerAgentStep { run_id: AgentRunId, revision: u64, text: String },
    SubmitReviewDecision(CompanionReviewDecision),
    ApproveTools { run_id: AgentRunId, gate: String, tools: Vec<GitVaneTool> },
}

impl CompanionAction {
    pub fn capability(&self) -> CompanionCapability {
        match self {
            Self::Decide { .. } => CompanionCapability::DecideApprovals,
            Self::CancelRun { .. } => CompanionCapability::CancelRuns,
            Self::TriggerAgentStep { .. } => CompanionCapability::SteerRuns,
            Self::SubmitReviewDecision(_) => CompanionCapability::SubmitReviews,
            Self::ApproveTools { .. } => CompanionCapability::ApproveTools,
        }
    }

    pub fn approves(&self) -> Option<bool> {
        match self {
            Self::Decide { approve, .. } => Some(*approve),
            Self::SubmitReviewDecision(decision) => Some(decision.approve),
            Self::CancelRun { .. } | Self::TriggerAgentStep { .. } | Self::ApproveTools { .. } => {
                None
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewDecision {
    pub repository: String,
    pub number: u64,
    pub head: String,
    pub approve: bool,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionActionRecord {
    pub device: String,
    pub fingerprint: String,
    pub name: String,
    pub sequence: u64,
    pub capability: CompanionCapability,
    pub approve: Option<bool>,
    pub target: String,
    pub at_ms: i64,
    pub outcome: CompanionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionOutcome {
    Started,
    Done,
    Failed { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionReply {
    Waiting,
    Paired { host: String, capabilities: BTreeSet<CompanionCapability> },
    Repositories { repositories: Vec<CompanionRepository> },
    Status { status: CompanionStatus },
    Worktrees { worktrees: Vec<CompanionWorktree> },
    Runs { runs: Vec<CompanionRun> },
    Reviews { reviews: Vec<CompanionReview> },
    ReviewSummary { summary: CompanionReviewSummary },
    Approvals { approvals: Vec<CompanionApproval> },
    ToolGate { gate: CompanionToolGate },
    Actions { actions: Vec<CompanionActionRecord> },
    Run { run: CompanionRun },
    Step { step: CompanionRunStep },
    LiveOutput { text: String },
    Output { text: String },
    Accepted,
    Refused { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRepository {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionStatus {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changed: usize,
    pub conflicted: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub files: Vec<CompanionFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFile {
    pub path: String,
    pub conflicted: bool,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionWorktree {
    pub name: String,
    pub branch: Option<String>,
    pub locked: bool,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRun {
    pub id: AgentRunId,
    pub title: Option<String>,
    pub kind: RunKind,
    pub state: RunState,
    pub revision: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRunStep {
    pub sequence: u64,
    pub kind: RunStepKind,
    pub state: RunStepState,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionApproval {
    pub execution: String,
    pub revision: u64,
    pub state: FlowExecutionState,
    pub repository: String,
    pub flow: String,
    pub title: String,
    pub target_branch: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionToolGate {
    pub run_id: AgentRunId,
    pub gate: String,
    pub scope: ToolApprovalScope,
    pub tools: Vec<CompanionTool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionTool {
    pub tool: GitVaneTool,
    pub permitted: bool,
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReview {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub state: PrQueryState,
    pub decision: Option<PrReviewDecision>,
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewSummary {
    pub review: CompanionReview,
    pub head: String,
    pub file_count: usize,
    pub files: Vec<CompanionReviewFile>,
    pub comment_count: usize,
    pub comments: Vec<CompanionReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewFile {
    pub path: String,
    pub kind: DiffFileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewComment {
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub thread: Option<String>,
    pub resolved: Option<bool>,
    pub created_at: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub node: String,
    pub secret: String,
    pub host: String,
    pub relay: Option<String>,
    pub addresses: Vec<SocketAddr>,
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("PairingLink").field("node", &self.node).finish_non_exhaustive()
    }
}

impl PairingLink {
    pub fn url(&self) -> Result<String> {
        let addresses = self.addresses.iter().map(ToString::to_string).collect::<Vec<_>>();
        let fields = [
            ("v", PAIRING_VERSION),
            ("node", self.node.as_str()),
            ("secret", self.secret.as_str()),
            ("name", self.host.as_str()),
        ];
        let routes = self.relay.iter().map(|relay| ("relay", relay.as_str()));
        let direct = addresses.iter().map(|address| ("addr", address.as_str()));
        Url::parse_with_params(PAIRING_URL, fields.into_iter().chain(routes).chain(direct))
            .map(Into::into)
            .map_err(|_| Error::Companion { reason: CompanionRejection::CodeUnavailable })
    }
}
