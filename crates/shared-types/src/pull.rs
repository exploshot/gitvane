use crate::RebaseExecution;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PullPolicy {
    FastForwardOnly,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequest {
    pub policy: PullPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PullStatus {
    UpToDate,
    FastForwarded,
    Merged,
    Rebased,
    Paused,
    Refused,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PullRefusalReason {
    MissingUpstream,
    DetachedHead,
    DirtyWorktree,
    OperationInProgress,
    Diverged,
    HeadChanged,
    UnrelatedHistories,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PullOutcome {
    pub branch_name: Option<String>,
    pub remote_name: Option<String>,
    pub upstream_ref: Option<String>,
    pub previous_oid: Option<String>,
    pub target_oid: Option<String>,
    pub head_oid: Option<String>,
    pub status: PullStatus,
    pub refusal_reason: Option<PullRefusalReason>,
    pub rebase: Option<RebaseExecution>,
}
