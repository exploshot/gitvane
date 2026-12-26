#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscardOperation {
    Paths,
    Hunk,
    ResetHard,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscardNotSavedReason {
    TooManyPaths,
    TooLarge,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardSummary {
    pub id: String,
    pub operation: DiscardOperation,
    pub created_at: i64,
    pub paths: Vec<String>,
    pub byte_size: u64,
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
pub struct DiscardConflict {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardRestoreOutcome {
    pub id: String,
    pub status: DiscardRestoreStatus,
    pub restored_paths: Vec<String>,
    pub conflicted_paths: Vec<DiscardConflict>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unstaged_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_restored_paths: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardCaptureOutcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discard_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsaved_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_saved: Option<DiscardNotSavedReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup_warning: Option<String>,
    #[serde(default)]
    pub evicted: usize,
}
