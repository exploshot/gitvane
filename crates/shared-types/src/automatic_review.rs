use serde::{Deserialize, Serialize};
use shared_errors::{AutomaticReviewRejection, Error, Result};

use crate::account_registry::AccountId;
use crate::agent_runtime::AgentRunId;
use crate::agent_tooling::{GitVaneTool, ModelField, ToolPath, ToolText};
use crate::review_target::valid_commit_oid;
use crate::{DiffSide, multiplan::ProviderPrIdentity};

pub const DEFAULT_DAILY_REVIEWS: u16 = 10;
pub const MAX_DAILY_REVIEWS: u16 = 100;
pub const REVIEW_RUNS: u16 = 2;
pub const MAX_REVIEW_FINDINGS: usize = 32;
pub const MAX_FINDING_PATTERN_BYTES: usize = 48;
pub const AUTOMATIC_REVIEW_TOOLS: [GitVaneTool; 5] = [
    GitVaneTool::CommitDiff,
    GitVaneTool::CodeGrep,
    GitVaneTool::CodeTree,
    GitVaneTool::BlobRead,
    GitVaneTool::CodeSearch,
];

const FIND_TASK_PREFIX: &str = "auto-review-find:";
const DISPROVE_TASK_PREFIX: &str = "auto-review-disprove:";

const fn rejected(reason: AutomaticReviewRejection) -> Error {
    Error::AutomaticReview { reason }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewStrictness {
    LikelyBugs,
    Design,
    Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingConcern {
    Bug,
    Design,
    Style,
}

impl ReviewStrictness {
    pub fn admits(self, concern: FindingConcern) -> bool {
        match concern {
            FindingConcern::Bug => true,
            FindingConcern::Design => self != Self::LikelyBugs,
            FindingConcern::Style => self == Self::Style,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingCertainty {
    Unsure,
    Likely,
    Certain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomaticReviewSettings {
    pub prepare_requested: bool,
    pub check_own: bool,
    pub strictness: ReviewStrictness,
    pub daily_limit: u16,
    pub account: Option<AccountId>,
    pub model: Option<ModelField>,
}

impl AutomaticReviewSettings {
    pub fn off() -> Self {
        Self {
            prepare_requested: false,
            check_own: false,
            strictness: ReviewStrictness::LikelyBugs,
            daily_limit: DEFAULT_DAILY_REVIEWS,
            account: None,
            model: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.daily_limit == 0 || self.daily_limit > MAX_DAILY_REVIEWS {
            return Err(rejected(AutomaticReviewRejection::DailyLimitInvalid));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FindingPattern(String);

impl FindingPattern {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for FindingPattern {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        let valid = value.len() <= MAX_FINDING_PATTERN_BYTES
            && value.split('-').all(|word| {
                !word.is_empty()
                    && word.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            });
        if !valid {
            return Err(rejected(AutomaticReviewRejection::PatternInvalid));
        }
        Ok(Self(value))
    }
}

impl From<FindingPattern> for String {
    fn from(pattern: FindingPattern) -> Self {
        pattern.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingState {
    Open,
    NotUseful,
    Solved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewFinding {
    pub id: String,
    pub found_at_head: String,
    pub file_path: ToolPath,
    pub side: DiffSide,
    pub line: u32,
    pub concern: FindingConcern,
    pub pattern: FindingPattern,
    pub title: ToolText,
    pub failure_case: ToolText,
    pub certainty: FindingCertainty,
    pub state: FindingState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewPass {
    Find,
    Disprove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomaticReviewTask {
    pub pass: ReviewPass,
    pub base_oid: String,
    pub head_oid: String,
}

impl AutomaticReviewTask {
    pub fn parse(task_ref: &str) -> Result<Option<Self>> {
        let (pass, range) = if let Some(range) = task_ref.strip_prefix(FIND_TASK_PREFIX) {
            (ReviewPass::Find, range)
        } else if let Some(range) = task_ref.strip_prefix(DISPROVE_TASK_PREFIX) {
            (ReviewPass::Disprove, range)
        } else {
            return Ok(None);
        };
        let invalid = || rejected(AutomaticReviewRejection::TaskInvalid);
        let (base_oid, head_oid) = range.split_once(':').ok_or_else(invalid)?;
        if !valid_commit_oid(base_oid)
            || !valid_commit_oid(head_oid)
            || base_oid.eq_ignore_ascii_case(head_oid)
        {
            return Err(invalid());
        }
        Ok(Some(Self { pass, base_oid: base_oid.to_owned(), head_oid: head_oid.to_owned() }))
    }

    pub fn task_ref(&self) -> String {
        let prefix = match self.pass {
            ReviewPass::Find => FIND_TASK_PREFIX,
            ReviewPass::Disprove => DISPROVE_TASK_PREFIX,
        };
        format!("{prefix}{}:{}", self.base_oid, self.head_oid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewTrigger {
    ReviewRequested,
    OwnPullRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewSkip {
    NoAgentChoice,
    AgentsNotAllowed,
    ForkNeedsIsolation,
    AgentNeedsIsolation,
    AntigravityNeedsPerson,
    IsolationUnavailable,
    NoAccount,
    DailyLimitReached,
    PullRequestClosed,
    ChangeTooLarge,
    HeadMoved,
    WaitedTooLong,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutomaticReviewState {
    Running { pass: ReviewPass, run_id: AgentRunId, candidates: Vec<ReviewFinding> },
    Ready,
    Skipped(ReviewSkip),
    Failed { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredAutomaticReview {
    pub directory_identity: String,
    pub pull_request: ProviderPrIdentity,
    pub number: u64,
    pub trigger: ReviewTrigger,
    pub base_oid: String,
    pub head_oid: String,
    pub reviewed_head: Option<String>,
    pub state: AutomaticReviewState,
    pub findings: Vec<ReviewFinding>,
    pub without_diff: Vec<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredAutomaticReviewRepository {
    pub directory_identity: String,
    pub settings: Option<AutomaticReviewSettings>,
    pub muted: Vec<FindingPattern>,
    pub counted_day: String,
    pub started_that_day: u16,
}
