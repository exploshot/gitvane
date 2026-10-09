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
pub const SIZE_INSIGHT_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LargeHistoryBlob {
    pub path: String,
    pub oid: String,
    pub size_bytes: u64,
    pub first_commit: String,
    pub last_commit: String,
    pub at_head: bool,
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
