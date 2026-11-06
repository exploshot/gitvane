use std::path::Path;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use specta::Type;

use crate::repository_unavailable::RepositoryUnavailableReason;

const FULL_PATH_SEPARATOR: char = '/';
const GIT_DIRECTORY_NAME: &str = ".git";
const INVALID_REPOSITORY_NAME: &str = "programme repository has no owner and name";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Programme {
    pub id: String,
    pub title: String,
    pub revision: i64,
    pub content_hash: String,
    pub repository_ids: Vec<String>,
    pub agent_questions_enabled: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeGroup {
    pub id: String,
    pub programme_id: String,
    pub label: String,
    pub order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderPrIdentity {
    pub provider_account_id: String,
    pub repository_remote_id: String,
    pub remote_pull_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum ProgrammePrSource {
    Provider {
        identity: ProviderPrIdentity,
    },
    Local {
        #[serde(rename = "branchRef")]
        branch_ref: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum ProgrammeRepositoryState {
    Available,
    NotOpenedLocally,
    Unavailable { reason: RepositoryUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeRepository {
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

impl ProgrammeRepository {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum ProgrammePrStatus {
    NotStarted,
    WaitsYou,
    NeedsFix,
    ReadyMerge,
    InProgress,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeCiStatus {
    Green,
    Red,
    Running,
    Flaky,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ProgrammeSize {
    S,
    M,
    L,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeStep {
    pub id: String,
    pub label: String,
    pub done: bool,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ProgrammeVerifyLocation {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeVerifyOutcome {
    Planned,
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeVerifyCheck {
    pub id: String,
    pub label: String,
    #[serde(rename = "where")]
    pub where_to_run: ProgrammeVerifyLocation,
    pub outcome: ProgrammeVerifyOutcome,
    pub evidence: Option<String>,
    pub observed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammePr {
    pub id: String,
    pub programme_id: String,
    pub key: String,
    pub source: ProgrammePrSource,
    pub repository_id: String,
    pub repository: ProgrammeRepository,
    pub repository_state: ProgrammeRepositoryState,
    pub group_id: String,
    pub title: String,
    pub stack_id: Option<String>,
    pub stack_position: Option<i64>,
    pub status: ProgrammePrStatus,
    pub ci: ProgrammeCiStatus,
    pub content_hash: String,
    pub steps: Vec<ProgrammeStep>,
    pub verify_checks: Vec<ProgrammeVerifyCheck>,
    pub size: ProgrammeSize,
    pub estimated_minutes: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeDependencyKind {
    Stack,
    Production,
    Relates,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeDependency {
    pub id: String,
    pub programme_id: String,
    pub from_pr_id: String,
    pub to_pr_id: String,
    pub kind: ProgrammeDependencyKind,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQuestionOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeQuestionSource {
    Rule,
    Manual,
    Agent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeQuestionState {
    Open,
    Suggested,
    Answered,
    Withdrawn,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQuestion {
    pub id: String,
    pub programme_id: String,
    pub pr_id: Option<String>,
    pub prompt: String,
    pub options: Vec<ProgrammeQuestionOption>,
    pub recommended_option_id: Option<String>,
    pub recommendation_note: Option<String>,
    pub required: bool,
    pub content_hash: String,
    pub source: ProgrammeQuestionSource,
    pub rule_id: Option<String>,
    pub state: ProgrammeQuestionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeDecision {
    pub question_id: String,
    pub option_id: String,
    pub note: Option<String>,
    pub answered_by: String,
    pub answered_at_ms: i64,
    pub question_content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeApprovedDecision {
    pub question_id: String,
    pub option_id: String,
    pub note: Option<String>,
    pub question_content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeApproval {
    pub pr_id: String,
    pub approved_content_hash: String,
    pub approved_by: String,
    pub approved_at_ms: i64,
    pub decisions: Vec<ProgrammeApprovedDecision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeReadMark {
    pub pr_id: String,
    pub read_content_hash: String,
    pub read_by: String,
    pub read_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeBuildWindow {
    pub programme_id: String,
    pub zone: String,
    pub local_start: String,
    pub local_end: Option<String>,
    pub days: Vec<i32>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeSnapshot {
    pub programme: Programme,
    pub groups: Vec<ProgrammeGroup>,
    pub prs: Vec<ProgrammePr>,
    pub dependencies: Vec<ProgrammeDependency>,
    pub questions: Vec<ProgrammeQuestion>,
    pub decisions: Vec<ProgrammeDecision>,
    pub approvals: Vec<ProgrammeApproval>,
    pub read_marks: Vec<ProgrammeReadMark>,
    pub build_window: Option<ProgrammeBuildWindow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProgrammeBucket {
    NeedsAnswer,
    NeedsApproval,
    ReadyToBuild,
    Waiting,
    InProgress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeBoardGroup {
    pub bucket: ProgrammeBucket,
    pub pr_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeRankReason {
    pub unblocked_keys: Vec<String>,
    pub unblocked_count: usize,
    pub eligible_descendant_count: usize,
    pub size: ProgrammeSize,
    pub estimated_minutes: Option<i64>,
    pub context_switch_cost: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeRankedPr {
    pub pr_id: String,
    pub key: String,
    pub bucket: ProgrammeBucket,
    pub reason: ProgrammeRankReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeCriticalPath {
    pub pr_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub minutes: i64,
    pub unknown_minute_pr_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeBlockingCycle {
    pub edge_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeGraphSnapshot {
    pub nodes: Vec<ProgrammePr>,
    pub lanes: Vec<ProgrammeGroup>,
    pub blocking_edges: Vec<ProgrammeDependency>,
    pub relates_edges: Vec<ProgrammeDependency>,
    pub critical_path: Option<ProgrammeCriticalPath>,
    pub blocking_cycle: Option<ProgrammeBlockingCycle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ProgrammeUnavailableReason {
    NotOpenedLocally,
    Missing,
    InvalidRepository,
    PermissionDenied,
}

impl From<RepositoryUnavailableReason> for ProgrammeUnavailableReason {
    fn from(reason: RepositoryUnavailableReason) -> Self {
        match reason {
            RepositoryUnavailableReason::Missing => Self::Missing,
            RepositoryUnavailableReason::InvalidRepository => Self::InvalidRepository,
            RepositoryUnavailableReason::PermissionDenied => Self::PermissionDenied,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeUnavailableRepository {
    pub repository_id: String,
    pub reason: ProgrammeUnavailableReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeAnalysis {
    pub snapshot: ProgrammeSnapshot,
    pub board: Vec<ProgrammeBoardGroup>,
    pub next: Vec<ProgrammeRankedPr>,
    pub graph: ProgrammeGraphSnapshot,
    pub unavailable_repositories: Vec<ProgrammeUnavailableRepository>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum ProgrammeBuildState {
    Queued {
        #[serde(rename = "waitingOnPrIds")]
        waiting_on_pr_ids: Vec<String>,
        #[serde(rename = "waitingOnChecks")]
        waiting_on_checks: bool,
    },
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeApprovalReceipt {
    pub approval: ProgrammeApproval,
    pub programme_revision: i64,
    pub build_state: ProgrammeBuildState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeApprovalState {
    Pending,
    Changed,
    Approved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammePrApprovalState {
    pub pr_id: String,
    pub state: ProgrammeApprovalState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQueuedBuild {
    pub pr_id: String,
    pub build_state: ProgrammeBuildState,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQuestionCount {
    pub pr_id: Option<String>,
    pub open_count: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQuestionList {
    pub questions: Vec<ProgrammeQuestion>,
    pub counts: Vec<ProgrammeQuestionCount>,
    pub revision: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQuestionMutation {
    pub question: ProgrammeQuestion,
    pub decision: Option<ProgrammeDecision>,
    pub revision: i64,
    pub pr_content_hash: Option<String>,
    pub repository_state: Option<ProgrammeRepositoryState>,
    pub counts: Vec<ProgrammeQuestionCount>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeAskRequest {
    pub programme_id: String,
    pub pr_id: Option<String>,
    pub prompt: String,
    pub options: Vec<String>,
    pub recommended_option_index: Option<u32>,
    pub recommendation_note: Option<String>,
    pub required: bool,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeAnswerRequest {
    pub programme_id: String,
    pub pr_id: Option<String>,
    pub question_id: String,
    pub option_id: String,
    pub note: Option<String>,
    pub expected_revision: i64,
    pub expected_question_hash: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeQuestionTransitionRequest {
    pub programme_id: String,
    pub pr_id: Option<String>,
    pub question_id: String,
    pub expected_revision: i64,
    pub expected_question_hash: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ProgrammeSuggestionResolution {
    Accept,
    Dismiss,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeSuggestionResolutionRequest {
    pub transition: ProgrammeQuestionTransitionRequest,
    pub resolution: ProgrammeSuggestionResolution,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgrammeAgentQuestionsRequest {
    pub programme_id: String,
    pub enabled: bool,
    pub expected_revision: i64,
}
