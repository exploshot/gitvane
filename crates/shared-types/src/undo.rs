#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UndoKind {
    Commit,
    Amend,
    MergeCommit,
    ResetSoft,
    ResetMixed,
    ResetHard,
    Merge,
    Rebase,
    Checkout,
    CreateBranch,
    RenameBranch,
    DeleteBranch,
    CreateTag,
    DeleteTag,
    StashSave,
    StashApply,
    StashDrop,
    StashPop,
    CherryPick,
    Revert,
    HistoryEdit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UndoStepStatus {
    Applied,
    Pending,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoStep {
    pub entry_id: String,
    pub kind: UndoKind,
    pub label: String,
    pub worktree_path: String,
    pub created_at_ms: i64,
    pub status: UndoStepStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoStepsListing {
    pub entries: Vec<UndoStep>,
    pub unreadable_entries: Vec<String>,
}
