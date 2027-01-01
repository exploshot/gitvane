use crate::{CommitNode, GraphLayoutRow, GraphPageRef};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitIndexStatus {
    pub snapshot: String,
    pub indexed_count: u64,
    pub is_complete: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitRange {
    pub snapshot: String,
    pub start: u64,
    pub nodes: Vec<CommitNode>,
    pub layout: Vec<GraphLayoutRow>,
    pub indexed_count: u64,
    pub is_complete: bool,
    pub layout_pending: bool,
    #[serde(default, skip_serializing_if = "crate::CommitMarks::is_empty")]
    pub marks: crate::CommitMarks,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryIndexStatus {
    pub snapshot: String,
    pub refs: Vec<GraphPageRef>,
    pub indexed_count: u64,
    pub is_complete: bool,
    pub total_count: Option<u64>,
}
