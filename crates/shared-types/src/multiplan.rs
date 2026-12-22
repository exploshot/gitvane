use std::path::Path;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::pull_request_ipc::{PrReviewDecision, PullRequestMergeability};
use crate::repository_unavailable::RepositoryUnavailableReason;

pub const MULTIPLAN_GOAL_MAX_CHARS: usize = 280;
const FULL_PATH_SEPARATOR: char = '/';
const GIT_DIRECTORY_NAME: &str = ".git";
const INVALID_REPOSITORY_NAME: &str = "multiplan repository has no owner and name";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Multiplan {
    pub id: String,
    pub title: String,
    pub goal: Option<String>,
    pub revision: i64,
    pub content_hash: String,
    pub repository_ids: Vec<String>,
    pub agent_questions_enabled: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanGroup {
    pub id: String,
    pub multiplan_id: String,
    pub label: String,
    pub order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderPrIdentity {
    pub provider_account_id: String,
    pub repository_remote_id: String,
    pub remote_pull_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum MultiplanPrSource {
    Provider {
        identity: ProviderPrIdentity,
    },
    Local {
        #[serde(rename = "branchRef")]
        branch_ref: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum MultiplanRepositoryState {
    Available,
    NotOpenedLocally,
    Unavailable { reason: RepositoryUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanRepository {
    pub owner: String,
    pub name: String,
    pub local_path: Option<String>,
}

fn invalid_repository() -> Error {
    Error::Validation { reason: INVALID_REPOSITORY_NAME.to_owned() }
}

fn checkout_path(git_directory: &str) -> &str {
    let path = Path::new(git_directory);
    let is_git_directory = path.file_name().is_some_and(|name| name == GIT_DIRECTORY_NAME);
    match path.parent().and_then(Path::to_str) {
        Some(parent) if is_git_directory && !parent.is_empty() => parent,
        _ => git_directory,
    }
}

impl MultiplanRepository {
    pub fn unresolved(repository_id: &str) -> Self {
        Self { owner: String::new(), name: repository_id.to_owned(), local_path: None }
    }

    pub fn from_full_path(full_path: &str, git_directory: Option<&str>) -> Result<Self> {
        let (owner, name) =
            full_path.rsplit_once(FULL_PATH_SEPARATOR).ok_or_else(invalid_repository)?;
        if owner.is_empty() || name.is_empty() {
            return Err(invalid_repository());
        }
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            local_path: git_directory.map(|directory| checkout_path(directory).to_owned()),
        })
    }

    pub fn nameless(repository_id: &str, git_directory: &str) -> Self {
        Self {
            owner: String::new(),
            name: repository_id.to_owned(),
            local_path: Some(checkout_path(git_directory).to_owned()),
        }
    }

    pub fn from_git_directory(git_directory: &str) -> Result<Self> {
        let checkout_directory = checkout_path(git_directory);
        let checkout = Path::new(checkout_directory);
        let name = checkout
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| *name != GIT_DIRECTORY_NAME)
            .ok_or_else(invalid_repository)?;
        let owner = match checkout.parent().and_then(Path::file_name) {
            Some(owner) => owner.to_str().ok_or_else(invalid_repository)?.to_owned(),
            None => String::new(),
        };
        Ok(Self { owner, name: name.to_owned(), local_path: Some(checkout_directory.to_owned()) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MultiplanPrStatus {
    NotStarted,
    WaitsYou,
    NeedsFix,
    ReadyMerge,
    InProgress,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanCiStatus {
    Green,
    Red,
    Running,
    Flaky,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MultiplanSize {
    S,
    M,
    L,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum MultiplanSelectorMatch {
    HeadRef { pattern: String },
    TitleToken { token: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanSelector {
    pub repository: String,
    pub matcher: MultiplanSelectorMatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanStep {
    pub id: String,
    pub label: String,
    pub done: bool,
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<MultiplanSelector>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MultiplanVerifyLocation {
    #[serde(rename = "unit")]
    Unit,
    #[serde(rename = "sandbox")]
    Sandbox,
    #[serde(rename = "PR CI")]
    PrCi,
    #[serde(rename = "review env")]
    ReviewEnv,
    #[serde(rename = "hardware")]
    Hardware,
    #[serde(rename = "upstream CI")]
    UpstreamCi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanVerifyOutcome {
    Planned,
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanVerifyCheck {
    pub id: String,
    pub label: String,
    #[serde(rename = "where")]
    pub where_to_run: MultiplanVerifyLocation,
    pub outcome: MultiplanVerifyOutcome,
    pub evidence: Option<String>,
    pub observed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanPrLiveState {
    pub review_decision: Option<PrReviewDecision>,
    pub mergeable: Option<PullRequestMergeability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanPr {
    pub id: String,
    pub multiplan_id: String,
    pub key: String,
    pub source: MultiplanPrSource,
    pub repository_id: String,
    pub repository: MultiplanRepository,
    pub repository_state: MultiplanRepositoryState,
    pub group_id: String,
    pub title: String,
    pub stack_id: Option<String>,
    pub stack_position: Option<i64>,
    pub status: MultiplanPrStatus,
    pub ci: MultiplanCiStatus,
    pub live_state: Option<MultiplanPrLiveState>,
    pub content_hash: String,
    pub steps: Vec<MultiplanStep>,
    pub verify_checks: Vec<MultiplanVerifyCheck>,
    pub size: MultiplanSize,
    pub estimated_minutes: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanDependencyKind {
    Stack,
    Production,
    #[serde(rename = "merge-first")]
    MergeFirst,
    Relates,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanDependency {
    pub id: String,
    pub multiplan_id: String,
    pub from_pr_id: String,
    pub to_pr_id: String,
    pub kind: MultiplanDependencyKind,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQuestionOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanQuestionSource {
    Rule,
    Manual,
    Agent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanQuestionState {
    Open,
    Suggested,
    Answered,
    Withdrawn,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQuestion {
    pub id: String,
    pub multiplan_id: String,
    pub pr_id: Option<String>,
    pub prompt: String,
    pub options: Vec<MultiplanQuestionOption>,
    pub recommended_option_id: Option<String>,
    pub recommendation_note: Option<String>,
    pub required: bool,
    pub content_hash: String,
    pub source: MultiplanQuestionSource,
    pub rule_id: Option<String>,
    pub state: MultiplanQuestionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanDecision {
    pub question_id: String,
    pub option_id: String,
    pub note: Option<String>,
    pub answered_by: String,
    pub answered_at_ms: i64,
    pub question_content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanApprovedDecision {
    pub question_id: String,
    pub option_id: String,
    pub note: Option<String>,
    pub question_content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanApproval {
    pub pr_id: String,
    pub approved_content_hash: String,
    pub approved_by: String,
    pub approved_at_ms: i64,
    pub decisions: Vec<MultiplanApprovedDecision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanReadMark {
    pub pr_id: String,
    pub read_content_hash: String,
    pub read_by: String,
    pub read_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanBuildWindow {
    pub multiplan_id: String,
    pub zone: String,
    pub local_start: String,
    pub local_end: Option<String>,
    pub days: Vec<i32>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "op", deny_unknown_fields)]
pub enum MultiplanPatchOp {
    #[serde(rename_all = "camelCase")]
    AddPr { key: String, title: String, repository_id: String, branch: String },
    #[serde(rename_all = "camelCase")]
    AddStep { pr_key: String, label: String, selector: Option<MultiplanSelector> },
    #[serde(rename_all = "camelCase")]
    RemoveStep { pr_key: String, step_id: String },
    #[serde(rename_all = "camelCase")]
    SetSelector { pr_key: String, step_id: String, selector: Option<MultiplanSelector> },
    #[serde(rename_all = "camelCase")]
    AddDependency { from_pr_key: String, to_pr_key: String, kind: MultiplanDependencyKind },
    #[serde(rename_all = "camelCase")]
    RemoveDependency { from_pr_key: String, to_pr_key: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiplanEdit {
    Patch(MultiplanPatchOp),
    SetTitle { title: String },
    PlanPr { title: String, repository_id: String, branch: Option<String> },
    LinkPr { pr: String, identity: ProviderPrIdentity },
    RenamePr { pr: String, title: String },
    RemovePr { pr: String },
    SetGroup { pr: String, label: Option<String> },
    RenameGroup { group: String, label: String },
    RemoveGroup { group: String },
    SetSize { pr: String, size: MultiplanSize },
    SetEstimate { pr: String, minutes: Option<i64> },
    RenameStep { pr: String, step_id: String, label: String },
    SetStepDone { pr: String, step_id: String, done: bool },
    MoveStep { pr: String, step_id: String, position: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanSnapshot {
    pub multiplan: Multiplan,
    pub groups: Vec<MultiplanGroup>,
    pub prs: Vec<MultiplanPr>,
    pub dependencies: Vec<MultiplanDependency>,
    pub questions: Vec<MultiplanQuestion>,
    pub decisions: Vec<MultiplanDecision>,
    pub approvals: Vec<MultiplanApproval>,
    pub read_marks: Vec<MultiplanReadMark>,
    pub build_window: Option<MultiplanBuildWindow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MultiplanBucket {
    NeedsAnswer,
    NeedsApproval,
    ReadyToBuild,
    Waiting,
    InProgress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanBoardGroup {
    pub bucket: MultiplanBucket,
    pub pr_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanRankReason {
    pub unblocked_keys: Vec<String>,
    pub unblocked_count: usize,
    pub eligible_descendant_count: usize,
    pub size: MultiplanSize,
    pub estimated_minutes: Option<i64>,
    pub context_switch_cost: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanRankedPr {
    pub pr_id: String,
    pub key: String,
    pub bucket: MultiplanBucket,
    pub reason: MultiplanRankReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanCriticalPath {
    pub pr_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub minutes: i64,
    pub unknown_minute_pr_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanBlockingCycle {
    pub edge_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanGraphSnapshot {
    pub nodes: Vec<MultiplanPr>,
    pub lanes: Vec<MultiplanGroup>,
    pub blocking_edges: Vec<MultiplanDependency>,
    pub relates_edges: Vec<MultiplanDependency>,
    pub critical_path: Option<MultiplanCriticalPath>,
    pub blocking_cycle: Option<MultiplanBlockingCycle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MultiplanUnavailableReason {
    NotOpenedLocally,
    Missing,
    InvalidRepository,
    PermissionDenied,
}

impl From<RepositoryUnavailableReason> for MultiplanUnavailableReason {
    fn from(reason: RepositoryUnavailableReason) -> Self {
        match reason {
            RepositoryUnavailableReason::Missing => Self::Missing,
            RepositoryUnavailableReason::InvalidRepository => Self::InvalidRepository,
            RepositoryUnavailableReason::PermissionDenied => Self::PermissionDenied,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanUnavailableRepository {
    pub repository_id: String,
    pub reason: MultiplanUnavailableReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanAnalysis {
    pub snapshot: MultiplanSnapshot,
    pub board: Vec<MultiplanBoardGroup>,
    pub next: Vec<MultiplanRankedPr>,
    pub graph: MultiplanGraphSnapshot,
    pub unavailable_repositories: Vec<MultiplanUnavailableRepository>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MultiplanFailure {
    CiRed,
    NeedsFix,
    ChangesRequested,
    Conflicting,
    ChecksFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MultiplanStandingState {
    Merged,
    Closed,
    Running,
    NeedsAnswer,
    Failing,
    Blocked,
    Unavailable,
    NeedsApproval,
    ReadyToMerge,
    ReadyToBuild,
    Approved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanStanding {
    pub pr_id: String,
    pub state: MultiplanStandingState,
    pub failure: Option<MultiplanFailure>,
    pub waits_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum MultiplanBuildState {
    Queued {
        #[serde(rename = "waitingOnPrIds")]
        waiting_on_pr_ids: Vec<String>,
        #[serde(rename = "waitingOnChecks")]
        waiting_on_checks: bool,
    },
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanApprovalReceipt {
    pub approval: MultiplanApproval,
    pub multiplan_revision: i64,
    pub build_state: MultiplanBuildState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanApprovalState {
    Pending,
    Changed,
    Approved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanPrApprovalState {
    pub pr_id: String,
    pub state: MultiplanApprovalState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQueuedBuild {
    pub pr_id: String,
    pub build_state: MultiplanBuildState,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQuestionCount {
    pub pr_id: Option<String>,
    pub open_count: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQuestionList {
    pub questions: Vec<MultiplanQuestion>,
    pub counts: Vec<MultiplanQuestionCount>,
    pub revision: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQuestionMutation {
    pub question: MultiplanQuestion,
    pub decision: Option<MultiplanDecision>,
    pub revision: i64,
    pub pr_content_hash: Option<String>,
    pub repository_state: Option<MultiplanRepositoryState>,
    pub counts: Vec<MultiplanQuestionCount>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanAskRequest {
    pub multiplan_id: String,
    pub pr_id: Option<String>,
    pub prompt: String,
    pub options: Vec<String>,
    pub recommended_option_index: Option<u32>,
    pub recommendation_note: Option<String>,
    pub required: bool,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanAnswerRequest {
    pub multiplan_id: String,
    pub pr_id: Option<String>,
    pub question_id: String,
    pub option_id: String,
    pub note: Option<String>,
    pub expected_revision: i64,
    pub expected_question_hash: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanQuestionTransitionRequest {
    pub multiplan_id: String,
    pub pr_id: Option<String>,
    pub question_id: String,
    pub expected_revision: i64,
    pub expected_question_hash: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiplanSuggestionResolution {
    Accept,
    Dismiss,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanSuggestionResolutionRequest {
    pub transition: MultiplanQuestionTransitionRequest,
    pub resolution: MultiplanSuggestionResolution,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MultiplanAgentQuestionsRequest {
    pub multiplan_id: String,
    pub enabled: bool,
    pub expected_revision: i64,
}
