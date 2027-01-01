use serde::{Deserialize, Serialize};

use crate::DiffFileStatus;

pub const MAX_CHANGED_FILES: usize = 500;
pub const MAX_CHANGED_COMMITS: usize = 50;
pub const MAX_CHANGED_PATHS_BYTES: usize = 48 * 1024;
pub const MAX_CHANGED_SUBJECT_BYTES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum AgentRunChanges {
    Available { changes: Box<AgentRunChangeSet> },
    NoLongerAvailable { reason: AgentRunChangesUnavailable },
    NotReadInTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRunChangesUnavailable {
    NotStarted,
    WorktreeGone,
    WorktreeChanged,
    StartUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunChangeSet {
    pub start_commit: String,
    pub commits: Vec<AgentRunChangedCommit>,
    pub commits_cut: bool,
    pub files: Vec<AgentRunChangedFile>,
    pub files_cut: bool,
    pub total_files: u64,
    pub added: u64,
    pub removed: u64,
    pub uncommitted: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunChangedCommit {
    pub oid: String,
    pub short_id: String,
    pub subject: String,
    pub committed_at_ms: i64,
    #[serde(default)]
    pub files: Vec<AgentRunChangedFile>,
    #[serde(default)]
    pub total_files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunChangedFile {
    pub path: String,
    pub status: DiffFileStatus,
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub binary: bool,
}
