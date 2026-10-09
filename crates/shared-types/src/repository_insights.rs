use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PrInsightsUnavailableReason {
    Repository,
    RemoteSession,
    ProviderLink,
    SyncedData,
    IncompleteSync,
    Store,
    TooManyPullRequests,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum RepositoryPrInsightsState {
    Available { insights: RepositoryPrInsights },
    Unavailable { reason: PrInsightsUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DurationSample {
    pub count: u64,
    pub median_seconds: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PrSizeBand {
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SizeReviewRounds {
    pub size: PrSizeBand,
    pub pull_requests: u64,
    pub reviewed_pull_requests: u64,
    pub review_rounds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryPrInsights {
    pub provider_repository_id: String,
    pub as_of: i64,
    pub medium_pr_lines: u64,
    pub large_pr_lines: u64,
    pub pull_requests: u64,
    pub merged_pull_requests: u64,
    pub closed_pull_requests: u64,
    pub open_pull_requests: u64,
    pub time_to_first_review: DurationSample,
    pub time_open: DurationSample,
    pub size_review_rounds: Vec<SizeReviewRounds>,
    pub sized_pull_requests: u64,
    pub large_pull_requests: u64,
    pub open_large_pull_requests: u64,
    pub large_share_percent: Option<u8>,
    pub suggest_split_into_stack: bool,
}
