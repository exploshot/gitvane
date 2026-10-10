use crate::agent_runtime::RunKind;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MessageAvailability {
    Available,
    Indexing,
    NoHistory,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MessageUnavailableReason {
    Repository,
    Worktree,
    RemoteSession,
    ReadFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum TicketPosition {
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum MessageWarning {
    SubjectTooLong,
    ExpectedConventional,
    ExpectedTicketPrefix,
    ExpectedTicketSuffix,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HistorySizeReport {
    pub schema_version: u32,
    pub snapshot: String,
    pub blobs: Vec<LargeHistoryBlob>,
    pub estimated_reclaimable_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum HistorySizeOutcome {
    Ready(HistorySizeReport),
    Unavailable { reason: HistorySizeUnavailable },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum HistorySizeUnavailable {
    Repository,
    Head,
    Path,
    ScanLimit,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryAgentRunStats {
    pub repository_id: String,
    pub by_agent_type: Vec<AgentTypeRunStats>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", content = "value", rename_all = "camelCase")]
pub enum RepositoryAgentRunStatsOutcome {
    Ready(RepositoryAgentRunStats),
    RepositoryUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogEntry {
    pub oid: String,
    pub subject: String,
    pub breaking: bool,
    pub breaking_note: Option<String>,
    pub ticket_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogGroup {
    pub kind: String,
    pub scope: Option<String>,
    pub commits: Vec<ChangelogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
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
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum GraphHeatRangeOutcome {
    Ready(GraphHeatRange),
    Unavailable { reason: GraphInsightUnavailableReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum GraphInsightUnavailableReason {
    Repository,
    RemoteSession,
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
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum GraphDateMapOutcome {
    Ready(GraphDateMap),
    Unavailable { reason: GraphInsightUnavailableReason },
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "status", content = "data", rename_all = "camelCase")]
pub enum GraphDateSelectionOutcome {
    Ready(GraphDateSelection),
    Unavailable { reason: GraphInsightUnavailableReason },
}
