use crate::agent_runtime::RunKind;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageAvailability {
    Available,
    Indexing,
    NoHistory,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageUnavailableReason {
    Repository,
    Worktree,
    RemoteSession,
    ReadFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TicketPosition {
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageWarning {
    SubjectTooLong,
    ExpectedConventional,
    ExpectedTicketPrefix,
    ExpectedTicketSuffix,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageInsights {
    pub availability: MessageAvailability,
    pub unavailable_reason: Option<MessageUnavailableReason>,
    pub history_complete: bool,
    pub sampled_commits: usize,
    pub conventional_percent: usize,
    pub conventional: bool,
    pub scopes: Vec<String>,
    pub ticket_keys: Vec<String>,
    pub ticket_position: Option<TicketPosition>,
    pub subject_lengths: Vec<usize>,
    pub subject_limit: Option<usize>,
    pub suggested_type: Option<String>,
    pub suggested_scope: Option<String>,
    pub warnings: Vec<MessageWarning>,
}

impl MessageInsights {
    pub fn unavailable(reason: MessageUnavailableReason) -> Self {
        Self {
            availability: MessageAvailability::Unavailable,
            unavailable_reason: Some(reason),
            history_complete: false,
            sampled_commits: 0,
            conventional_percent: 0,
            conventional: false,
            scopes: Vec::new(),
            ticket_keys: Vec::new(),
            ticket_position: None,
            subject_lengths: Vec::new(),
            subject_limit: None,
            suggested_type: None,
            suggested_scope: None,
            warnings: Vec::new(),
        }
    }
}
pub const SIZE_INSIGHT_LIMIT: usize = 20;
pub const SIZE_INSIGHT_PATH_BYTES: usize = 4_096;
pub const SIZE_INSIGHT_SCHEMA_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeHistoryBlob {
    pub path: String,
    pub oid: String,
    pub size_bytes: u64,
    pub first_commit: String,
    pub last_commit: String,
    pub at_head: bool,
    pub retained_at_head: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySizeReport {
    pub schema_version: u32,
    pub snapshot: String,
    pub blobs: Vec<LargeHistoryBlob>,
    pub estimated_reclaimable_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum HistorySizeOutcome {
    Ready(HistorySizeReport),
    Unavailable { reason: HistorySizeUnavailable },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistorySizeUnavailable {
    Repository,
    Head,
    Path,
    ScanLimit,
    Shallow,
    Changed,
    RemoteSession,
}
pub const MAX_AGENT_RUN_TOKENS: u64 = 1_000_000_000_000;
pub const MAX_AGENT_RUN_COST_MICROS_USD: u64 = 1_000_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRunUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cost_micros_usd: Option<u64>,
}

impl AgentRunUsage {
    pub fn valid(&self) -> bool {
        [
            self.input_tokens,
            self.output_tokens,
            self.cached_input_tokens,
            self.cache_creation_input_tokens,
        ]
        .into_iter()
        .all(|tokens| tokens.is_none_or(|count| count <= MAX_AGENT_RUN_TOKENS))
            && self.cost_micros_usd.is_none_or(|cost| cost <= MAX_AGENT_RUN_COST_MICROS_USD)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTypeRunStats {
    pub kind: RunKind,
    pub run_count: u64,
    pub completed_count: u64,
    pub failed_count: u64,
    pub cancelled_count: u64,
    pub active_count: u64,
    pub total_duration_ms: u64,
    pub measured_duration_count: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub measured_usage_count: u64,
    pub cost_micros_usd: Option<u64>,
    pub measured_cost_count: u64,
    #[serde(default)]
    pub subscription_run_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryAgentRunStats {
    pub repository_id: String,
    pub by_agent_type: Vec<AgentTypeRunStats>,
    pub by_agent: Vec<AgentToolRunStats>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolRunStats {
    pub agent: Option<crate::AgentCli>,
    pub provider: Option<String>,
    pub run_count: u64,
    pub finished_count: u64,
    pub completed_count: u64,
    pub total_duration_ms: u64,
    pub delivered_count: u64,
    pub merged_count: u64,
    pub edited_count: u64,
    pub edit_known_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "value", rename_all = "camelCase")]
pub enum RepositoryAgentRunStatsOutcome {
    Ready(RepositoryAgentRunStats),
    RepositoryUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OwnershipGapUnavailability {
    #[serde(rename = "ownership syntax unknown")]
    SyntaxUnknown,
    #[serde(untagged)]
    Limited(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipGapFile {
    pub path: String,
    pub commit_count: u32,
    pub insertions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnershipGapDirectory {
    pub path: String,
    pub uncovered_hotspot_files: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OwnershipGaps {
    Available {
        since: i64,
        #[serde(rename = "codeownersPath")]
        codeowners_path: Option<String>,
        files: Vec<OwnershipGapFile>,
        directories: Vec<OwnershipGapDirectory>,
    },
    IndexBuilding,
    SnapshotReplaced,
    Unavailable {
        reason: OwnershipGapUnavailability,
    },
    RepositoryUnavailable {
        reason: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityGrouping {
    Day,
    Week,
    Month,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityQuery {
    pub from_day: i64,
    pub through_day: i64,
    pub grouping: ActivityGrouping,
    pub selection: Option<ActivitySelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySelection {
    pub from_day: i64,
    pub through_day: i64,
    pub weekday: Option<u8>,
    pub hour: Option<u8>,
    pub offset: u64,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityMatches {
    pub commits: Vec<ActivityCommit>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityCommit {
    pub sha: String,
    pub summary: String,
    pub author: String,
    pub timestamp: i64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityDay {
    pub day: i64,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPunch {
    pub weekday: u8,
    pub hour: u8,
    pub commits: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityVolume {
    pub start_day: i64,
    pub commits: u64,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RepositoryActivity {
    Ready {
        snapshot: String,
        #[serde(rename = "indexedCount")]
        indexed_count: u64,
        #[serde(rename = "isComplete")]
        is_complete: bool,
        #[serde(rename = "countsComplete")]
        counts_complete: bool,
        #[serde(rename = "lineIndexedCount")]
        line_indexed_count: u64,
        #[serde(rename = "linesComplete")]
        lines_complete: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityUnavailableReason {
    Repository,
    RemoteSession,
    HistoryIndex,
    Cache,
}

pub const INSIGHT_REPOSITORY_REASON: &str = "repository";
pub const INSIGHT_REMOTE_SESSION_REASON: &str = "remoteSession";
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum RepositoryPrInsightsState {
    Available { insights: RepositoryPrInsights },
    Unavailable { reason: PrInsightsUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DurationSample {
    pub count: u64,
    pub median_seconds: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrSizeBand {
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SizeReviewRounds {
    pub size: PrSizeBand,
    pub pull_requests: u64,
    pub reviewed_pull_requests: u64,
    pub review_rounds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
pub const CI_INSIGHT_MAX_NAME_BYTES: usize = 256;
pub const CI_INSIGHT_MAX_ID_BYTES: usize = 128;
const SHA1_OID_HEX_BYTES: usize = 40;
const SHA256_OID_HEX_BYTES: usize = 64;
pub const CI_INSIGHT_TREND_LIMIT: usize = 30;
pub const CI_INSIGHT_SLOWEST_LIMIT: usize = 10;
pub const CI_STATUS_ATTEMPT_PREFIX: &str = "status:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckAttempt {
    pub id: String,
    pub name: String,
    pub head_oid: String,
    pub conclusion: Option<String>,
    pub started_at_seconds: Option<i64>,
    pub completed_at_seconds: Option<i64>,
    #[serde(default)]
    pub attempt: Option<u32>,
    #[serde(default)]
    pub workflow: Option<String>,
}

impl CiCheckAttempt {
    pub fn is_valid(&self) -> bool {
        let bounded = |text: &str| {
            text.len() <= CI_INSIGHT_MAX_NAME_BYTES && !text.chars().any(char::is_control)
        };
        !self.id.is_empty()
            && self.id.len() <= CI_INSIGHT_MAX_ID_BYTES
            && !self.name.is_empty()
            && bounded(&self.name)
            && self.workflow.as_deref().is_none_or(bounded)
            && matches!(self.head_oid.len(), SHA1_OID_HEX_BYTES | SHA256_OID_HEX_BYTES)
            && self.head_oid.bytes().all(|byte| byte.is_ascii_hexdigit())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiDurationPoint {
    pub head_oid: String,
    pub completed_at_seconds: i64,
    pub duration_seconds: u64,
    pub conclusion: Option<String>,
    pub attempt: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiHeadDuration {
    pub head_oid: String,
    pub completed_at_seconds: i64,
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiCheckTrend {
    pub name: String,
    pub observed_heads: u32,
    pub flaky_heads: u32,
    pub flake_rate_percent: Option<u32>,
    pub duration_trend: Vec<CiDurationPoint>,
    pub head_durations: Vec<CiHeadDuration>,
    pub check_id: Option<String>,
    pub workflow: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiSlowJob {
    pub name: String,
    pub head_oid: String,
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiInsightsReport {
    pub repository_id: String,
    pub branch: String,
    pub observed_attempts: u32,
    pub checks: Vec<CiCheckTrend>,
    pub diagnostics: Vec<CiInsightDiagnostic>,
    pub slowest_jobs: Vec<CiSlowJob>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CiInsightDiagnostic {
    pub run_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CiInsightsUnavailableReason {
    RepositoryUnavailable,
    RemoteSession,
    ProviderUnavailable,
    NoCheckHistory,
    HistoryIncomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "data")]
pub enum CiInsights {
    Ready(CiInsightsReport),
    Unavailable { reason: CiInsightsUnavailableReason },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogEntry {
    pub oid: String,
    pub subject: String,
    pub breaking: bool,
    pub breaking_note: Option<String>,
    pub ticket_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogGroup {
    pub kind: String,
    pub scope: Option<String>,
    pub commits: Vec<ChangelogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct CouplingRelation {
    pub path: String,
    pub companion: String,
    pub support: u32,
    pub path_commits: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CouplingUnavailableReason {
    Repository,
    RemoteSession,
    Cache,
    SelectionLimit { selected: usize, limit: usize },
}

pub const GRAPH_HEAT_RANGE_LIMIT: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphHeatMetric {
    Churn,
    FilesChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatPoint {
    pub position: u64,
    pub value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphHeatRange {
    pub snapshot: String,
    pub start: u64,
    pub metric: GraphHeatMetric,
    pub points: Vec<GraphHeatPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum GraphHeatRangeOutcome {
    Ready(GraphHeatRange),
    Unavailable { reason: GraphInsightUnavailableReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphInsightUnavailableReason {
    Repository,
    RemoteSession,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateBin {
    pub start_timestamp: i64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateMap {
    pub snapshot: String,
    pub indexed_count: u64,
    pub earliest_timestamp: i64,
    pub latest_timestamp: i64,
    pub bins: Vec<GraphDateBin>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum GraphDateMapOutcome {
    Ready(GraphDateMap),
    Unavailable { reason: GraphInsightUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphDateSelection {
    pub snapshot: String,
    pub indexed_count: u64,
    pub from_timestamp: i64,
    pub to_timestamp: i64,
    pub first_position: Option<u64>,
    pub last_position: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum GraphDateSelectionOutcome {
    Ready(GraphDateSelection),
    Unavailable { reason: GraphInsightUnavailableReason },
}
