use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipGapFile {
    pub path: String,
    pub commit_count: u32,
    pub insertions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipGapDirectory {
    pub path: String,
    pub uncovered_hotspot_files: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OwnershipGaps {
    Available {
        since: i64,
        codeowners_path: Option<String>,
        files: Vec<OwnershipGapFile>,
        directories: Vec<OwnershipGapDirectory>,
    },
    IndexBuilding,
    SnapshotReplaced,
    Unavailable {
        reason: String,
    },
    RepositoryUnavailable {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityGrouping {
    Day,
    Week,
    Month,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityQuery {
    pub from_day: i64,
    pub through_day: i64,
    pub grouping: ActivityGrouping,
    pub selection: Option<ActivitySelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySelection {
    pub from_day: i64,
    pub through_day: i64,
    pub weekday: Option<u8>,
    pub hour: Option<u8>,
    pub offset: u64,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityMatches {
    pub commits: Vec<ActivityCommit>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityCommit {
    pub sha: String,
    pub summary: String,
    pub timestamp: i64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityDay {
    pub day: i64,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPunch {
    pub weekday: u8,
    pub hour: u8,
    pub commits: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActivityVolume {
    pub start_day: i64,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RepositoryActivity {
    Ready {
        snapshot: String,
        #[serde(rename = "indexedCount")]
        indexed_count: u64,
        #[serde(rename = "isComplete")]
        is_complete: bool,
        calendar: Vec<ActivityDay>,
        #[serde(rename = "punchCard")]
        punch_card: Vec<ActivityPunch>,
        volume: Vec<ActivityVolume>,
        largest: Vec<ActivityCommit>,
        matches: Option<ActivityMatches>,
    },
    Building,
    Unavailable {
        reason: ActivityUnavailableReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ActivityUnavailableReason {
    Repository,
    RemoteSession,
    HistoryIndex,
    Cache,
}

pub const INSIGHT_REPOSITORY_REASON: &str = "repository";
pub const INSIGHT_REMOTE_SESSION_REASON: &str = "remoteSession";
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

pub const CI_INSIGHT_MAX_ATTEMPTS: usize = 512;
pub const CI_INSIGHT_TREND_LIMIT: usize = 30;
pub const CI_INSIGHT_SLOWEST_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckAttempt {
    pub id: String,
    pub name: String,
    pub head_oid: String,
    pub conclusion: Option<String>,
    pub started_at_seconds: Option<i64>,
    pub completed_at_seconds: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiDurationPoint {
    pub head_oid: String,
    pub completed_at_seconds: i64,
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckTrend {
    pub name: String,
    pub observed_heads: u32,
    pub flaky_heads: u32,
    pub flake_rate_percent: Option<u32>,
    pub duration_trend: Vec<CiDurationPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiSlowJob {
    pub name: String,
    pub head_oid: String,
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CiInsightsReport {
    pub repository_id: String,
    pub branch: String,
    pub observed_attempts: u32,
    pub checks: Vec<CiCheckTrend>,
    pub slowest_jobs: Vec<CiSlowJob>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CiInsightsUnavailableReason {
    RepositoryUnavailable,
    RemoteSession,
    ProviderUnavailable,
    NoCheckHistory,
    HistoryIncomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum CiInsights {
    Ready(CiInsightsReport),
    Unavailable { reason: CiInsightsUnavailableReason },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogEntry {
    pub oid: String,
    pub subject: String,
    pub breaking: bool,
    pub breaking_note: Option<String>,
    pub ticket_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogGroup {
    pub kind: String,
    pub scope: Option<String>,
    pub commits: Vec<ChangelogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogReport {
    pub from_ref: String,
    pub to_ref: String,
    pub groups: Vec<ChangelogGroup>,
    pub breaking_changes: Vec<ChangelogEntry>,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingCommit {
    pub oid: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouplingSnapshot {
    pub head: String,
    pub commits: Vec<CouplingCommit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CouplingRelation {
    pub path: String,
    pub companion: String,
    pub support: u32,
    pub path_commits: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CouplingReport {
    Ready {
        #[serde(rename = "windowCommits")]
        window_commits: u32,
        #[serde(rename = "eligibleCommits")]
        eligible_commits: u32,
        #[serde(rename = "observedPaths")]
        observed_paths: Vec<String>,
        #[serde(rename = "unobservedPaths")]
        unobserved_paths: Vec<String>,
        relations: Vec<CouplingRelation>,
        missing: Vec<CouplingRelation>,
    },
    Unavailable {
        reason: CouplingUnavailableReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CouplingUnavailableReason {
    Repository,
    RemoteSession,
    Cache,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum GraphHeatMetric {
    Churn,
    FilesChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatPoint {
    pub position: u64,
    pub value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatRange {
    pub snapshot: String,
    pub start: u64,
    pub metric: GraphHeatMetric,
    pub points: Vec<GraphHeatPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateBin {
    pub start_timestamp: i64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateMap {
    pub snapshot: String,
    pub indexed_count: u64,
    pub earliest_timestamp: i64,
    pub latest_timestamp: i64,
    pub bins: Vec<GraphDateBin>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateSelection {
    pub snapshot: String,
    pub indexed_count: u64,
    pub from_timestamp: i64,
    pub to_timestamp: i64,
    pub first_position: Option<u64>,
    pub last_position: Option<u64>,
}
