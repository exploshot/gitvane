use serde::{Deserialize, Serialize};
use specta::Type;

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
