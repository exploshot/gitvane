use serde::{Deserialize, Serialize};

pub const CI_RUN_PAGE_SIZE: usize = 50;
pub const CI_INPUT_LIMIT: usize = 25;
pub const CI_INPUT_NAME_BYTES: usize = 100;
pub const CI_INPUT_VALUE_BYTES: usize = 4_096;
pub const CI_INPUT_CHOICE_LIMIT: usize = 64;
pub const CI_WORKFLOW_LIMIT: usize = 40;
pub const CI_TRUE_VALUE: &str = "true";
pub const CI_FALSE_VALUE: &str = "false";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CiRunState {
    Queued,
    Running,
    Success,
    Failure,
    Cancelled,
    Skipped,
    Waiting,
    Unknown,
}

impl CiRunState {
    pub fn finished(self) -> bool {
        matches!(self, Self::Success | Self::Failure | Self::Cancelled | Self::Skipped)
    }

    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::Waiting => "waiting",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiRun {
    pub id: String,
    pub name: String,
    pub title: Option<String>,
    pub number: Option<u64>,
    pub ref_name: Option<String>,
    pub head_oid: String,
    pub actor: Option<String>,
    pub state: CiRunState,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub web_url: Option<String>,
    pub attempt: Option<u32>,
    pub workflow_path: Option<String>,
}

impl CiRun {
    pub fn duration_seconds(&self) -> Option<u64> {
        span_seconds(self.started_at, self.finished_at)
    }
}

pub fn span_seconds(started: Option<i64>, finished: Option<i64>) -> Option<u64> {
    started.zip(finished).and_then(|(from, to)| u64::try_from(to.checked_sub(from)?).ok())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiRunFilter {
    pub branch: Option<String>,
    pub state: Option<CiRunState>,
    pub workflow: Option<String>,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiRunPage {
    pub runs: Vec<CiRun>,
    pub next_page: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiStep {
    pub name: String,
    pub state: CiRunState,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiJob {
    pub id: String,
    pub name: String,
    pub stage: Option<String>,
    pub state: CiRunState,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub web_url: Option<String>,
    pub needs: Vec<String>,
    pub steps: Vec<CiStep>,
    pub has_log: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiJobPlan {
    pub key: String,
    pub name: Option<String>,
    pub needs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiRunDetail {
    pub run: CiRun,
    pub jobs: Vec<CiJob>,
    pub jobs_offered: bool,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiRunSnapshot {
    pub detail: CiRunDetail,
    pub run_validator: Option<String>,
    pub jobs_validator: Option<String>,
    pub bridges_validator: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum CiInputKind {
    Text,
    Boolean,
    Number,
    Array,
    Choice(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiInput {
    pub name: String,
    pub description: Option<String>,
    pub default: Option<String>,
    pub required: bool,
    pub variable: bool,
    pub kind: CiInputKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiWorkflow {
    pub id: String,
    pub name: String,
    pub inputs: Vec<CiInput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CiAction {
    RerunAll,
    RerunFailed,
    Cancel,
    Start,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CiBlocked {
    Provider,
    ReadOnlySignIn,
    NoWriteAccess,
    ServerVersion,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiActionSupport {
    pub rerun_all: Option<CiBlocked>,
    pub rerun_failed: Option<CiBlocked>,
    pub cancel: Option<CiBlocked>,
    pub start: Option<CiBlocked>,
    pub logs: Option<CiBlocked>,
}

impl CiActionSupport {
    pub fn blocked(&self, action: CiAction) -> Option<CiBlocked> {
        match action {
            CiAction::RerunAll => self.rerun_all,
            CiAction::RerunFailed => self.rerun_failed,
            CiAction::Cancel => self.cancel,
            CiAction::Start => self.start,
        }
    }
}
