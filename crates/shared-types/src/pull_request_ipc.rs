use specta::Type;

use crate::pr_query::PrQueryState;
use crate::team_membership::PrTeamMembershipStatus;

pub const MAX_PULL_REQUEST_PAGE_SIZE: u32 = 100;
pub const MIN_PULL_REQUEST_PAGE_SIZE: u32 = 1;
pub const PULL_REQUEST_LIST_LIMIT: u32 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrSyncStatus {
    Partial,
    Complete,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrStaleReason {
    RefreshInProgress,
    // see NGG-322: a Partial row past the stall bound, resumable
    RefreshStalled,
    Authentication,
    RateLimited,
    Provider,
    InvalidPage,
    PageCap,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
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
    },
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrPageResponse {
    pub items: Vec<NormalizedPullRequest>,
    pub page: u32,
    pub limit: u32,
    pub returned: usize,
    // see NGG-320: store cache window exceeded PULL_REQUEST_LIST_LIMIT
    pub truncated: bool,
    pub freshness: PrCacheFreshness,
    pub provider_account_id: String,
    pub needs_fact_refresh: bool,
}
