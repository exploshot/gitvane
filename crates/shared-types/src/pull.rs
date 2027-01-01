use crate::RebaseExecution;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullPolicy {
    FastForwardOnly,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullTarget {
    pub remote_name: String,
    pub branch_name: String,
    pub expected_oid: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PullTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_branch: Option<String>,
    pub policy: PullPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRefusalReason {
    MissingUpstream,
    UpstreamGone,
    DetachedHead,
    DirtyWorktree,
    OperationInProgress,
    Diverged,
    HeadChanged,
    RemoteChanged,
    UnrelatedHistories,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullOutcome {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_changes: Option<crate::SwitchReturnOutcome>,
    pub branch_name: Option<String>,
    pub remote_name: Option<String>,
    pub upstream_ref: Option<String>,
    pub previous_oid: Option<String>,
    pub target_oid: Option<String>,
    pub head_oid: Option<String>,
    pub status: PullStatus,
    pub refusal_reason: Option<PullRefusalReason>,
    pub rebase: Option<RebaseExecution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_in_git: Vec<String>,
}
