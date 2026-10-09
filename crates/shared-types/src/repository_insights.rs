use serde::{Deserialize, Serialize};
use specta::Type;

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
    HistoryIndex,
    Cache,
}
