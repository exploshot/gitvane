#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscardSide {
    Staged,
    Unstaged,
    Untracked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscardOperation {
    Paths,
    Hunk,
    ResetHard,
    MergeAbort,
    WorktreeRemoval,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardFileState {
    pub mode: u32,
    pub oid: String,
    pub symlink: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardFileEntry {
    pub path: String,
    pub side: DiscardSide,
    pub original: DiscardFileState,
    pub baseline: Option<DiscardFileState>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DiscardPayload {
    Files { entries: Vec<DiscardFileEntry> },
    // see NGG-4365: a merge-abort backup already written to disk by the
    // existing merge_discard.rs mechanism; the ledger only tracks it for
    // listing, retention and cleanup, it does not duplicate the content.
    External { backup_path: String, affected_paths: Vec<String> },
}

// see NGG-4365: format_version guards the ledger layout the way
// SCHEMA_VERSION guards the redb layout; bump it on any incompatible change.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardManifest {
    pub format_version: u32,
    pub id: String,
    pub operation: DiscardOperation,
    pub created_at: i64,
    pub total_bytes: u64,
    pub payload: DiscardPayload,
    pub ignored_paths: Vec<String>,
    pub oversized_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardSummary {
    pub id: String,
    pub operation: DiscardOperation,
    pub created_at: i64,
    pub paths: Vec<String>,
    pub byte_size: u64,
    pub ignored_paths: Vec<String>,
    pub oversized_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardListing {
    pub entries: Vec<DiscardSummary>,
    pub budget_bytes_used: u64,
    pub budget_bytes_max: u64,
    pub retention_days: u32,
    pub unreadable_entries: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscardRestoreStatus {
    Applied,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardRestoreOutcome {
    pub id: String,
    pub status: DiscardRestoreStatus,
    pub restored_paths: Vec<String>,
    pub conflicted_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardCleanupReport {
    pub removed_entries: usize,
    pub removed_bytes: u64,
    pub unreadable_entries: Vec<String>,
}
