use crate::pr_query::PrQueryState;
use crate::team_membership::PrTeamMembershipStatus;

pub const MAX_PULL_REQUEST_PAGE_SIZE: u32 = 100;
pub const MIN_PULL_REQUEST_PAGE_SIZE: u32 = 1;
pub const PULL_REQUEST_LIST_LIMIT: u32 = 2_000;
pub const MAX_AVATAR_URL_BYTES: usize = 2_048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrSyncStatus {
    Partial,
    Complete,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrStaleReason {
    RefreshInProgress,
    // a Partial row past the stall bound, resumable
    RefreshStalled,
    Expired,
    Authentication,
    RateLimited,
    Provider,
    InvalidPage,
    PageCap,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum PrCacheFreshness {
    Fresh {
        #[serde(rename = "fetchedAt")]
        fetched_at: i64,
    },
    Stale {
        #[serde(rename = "fetchedAt")]
        fetched_at: Option<i64>,
        reason: PrStaleReason,
    },
    Offline,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum PrSyncSummary {
    Synced {
        #[serde(rename = "pagesWalked")]
        pages_walked: usize,
        status: PrSyncStatus,
        #[serde(rename = "providerAccountId")]
        provider_account_id: String,
        #[serde(rename = "teamMembership")]
        team_membership: PrTeamMembershipStatus,
        skipped: usize,
    },
    Unsupported,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDisplay {
    pub draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_avatar_url: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub author_is_bot: bool,
    pub head_branch: Option<String>,
    pub base_branch: Option<String>,
    pub ci_rollup: Option<String>,
    pub ci_success_count: Option<i64>,
    pub ci_failure_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_cancelled_count: Option<i64>,
    pub ci_pending_count: Option<i64>,
    pub reviewers: Option<Vec<PullRequestReviewerDisplay>>,
    pub assignees: Option<Vec<PullRequestReviewerDisplay>>,
    pub comment_count: Option<i64>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changed_file_count: Option<i64>,
    pub labels: Option<Vec<PullRequestLabelDisplay>>,
    pub description: Option<String>,
    pub stack_position: Option<i64>,
    pub stack_size: Option<i64>,
    pub stack_name: Option<String>,
    pub created_at: Option<i64>,
    pub closed_at: Option<i64>,
    pub mergeability: Option<PullRequestMergeability>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestMergeability {
    Mergeable,
    Conflicting,
}

impl PullRequestMergeability {
    pub fn from_conflict(has_conflict: Option<bool>) -> Option<Self> {
        has_conflict
            .map(|conflicting| if conflicting { Self::Conflicting } else { Self::Mergeable })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReviewerDisplay {
    pub kind: Option<PullRequestReviewerDisplayKind>,
    pub login: String,
    pub avatar_url: Option<String>,
    pub state: Option<PullRequestReviewerDisplayState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestReviewerDisplayState {
    Requested,
    Pending,
    Commented,
    Approved,
    ChangesRequested,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PullRequestReviewerDisplayKind {
    User,
    Team,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestLabelDisplay {
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NormalizedPullRequest {
    pub id: String,
    pub provider_repository_id: String,
    pub remote_pull_request_id: String,
    pub number: i32,
    pub title: String,
    pub state: PrQueryState,
    pub head_oid: String,
    pub fetched_at: i64,
    pub base_oid: Option<String>,
    pub author: Option<String>,
    pub labels: Option<Vec<String>>,
    pub review_decision: Option<PrReviewDecision>,
    pub provider_updated_at: Option<i64>,
    pub display: PullRequestDisplay,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrPageResponse {
    pub items: Vec<NormalizedPullRequest>,
    pub page: u32,
    pub limit: u32,
    pub returned: usize,
    pub has_more: bool,
    // Store cache window exceeded PULL_REQUEST_LIST_LIMIT
    pub truncated: bool,
    pub freshness: PrCacheFreshness,
    pub provider_account_id: String,
    pub needs_fact_refresh: bool,
}
