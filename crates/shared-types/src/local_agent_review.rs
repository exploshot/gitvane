use serde::{Deserialize, Serialize};
use specta::Type;

use crate::agent_runtime::AgentRunId;
use crate::{DiffSide, LocalPullRequestId, LocalPullRequestRevisionOid};

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartLocalAgentReviewRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListLocalAgentReviewsRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettleLocalAgentSuggestionRequest {
    pub repository_path: String,
    pub local_pull_request_id: LocalPullRequestId,
    pub expected_revision_oid: LocalPullRequestRevisionOid,
    pub suggestion_id: String,
    pub accept: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LocalAgentReviewAvailability {
    RepositoryUnavailable,
    WorktreeUnavailable,
    PullRequestUnavailable,
    RevisionChanged,
    RuntimeUnavailable,
    MalformedOutput,
    DiffUnavailable,
    SuggestionUnavailable,
    StorageUnavailable,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LocalAgentSuggestionState {
    Pending,
    Accepted,
    Rejected,
    Stale,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalAgentSuggestion {
    pub id: String,
    pub run_id: AgentRunId,
    pub source_revision_oid: LocalPullRequestRevisionOid,
    pub file_path: String,
    pub side: DiffSide,
    pub line: u32,
    pub body: String,
    pub replacement: Option<String>,
    pub state: LocalAgentSuggestionState,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalAgentReviewReport {
    pub run_id: AgentRunId,
    pub source_revision_oid: LocalPullRequestRevisionOid,
    pub dependency_audit: String,
    pub api_audit: String,
    pub suggestions: Vec<LocalAgentSuggestion>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum LocalAgentReviewOutcome {
    Available(LocalAgentReviewReport),
    Unavailable(LocalAgentReviewAvailability),
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum LocalAgentReviewListOutcome {
    Available { reports: Vec<LocalAgentReviewReport> },
    Unavailable(LocalAgentReviewAvailability),
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum LocalAgentSuggestionOutcome {
    Accepted,
    Rejected,
    Unavailable(LocalAgentReviewAvailability),
}
