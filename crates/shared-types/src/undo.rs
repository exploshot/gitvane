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
    EditCommit,
    MoveBranch,
    TrackBranch,
    ExchangeBranches,
    RemoveWorktree,
    Operation,
    SavedFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UndoStepStatus {
    Applied,
    Undone,
    Superseded,
    Pending,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoStep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_effect: Option<UndoRefEffect>,
    pub moves_files: bool,
    pub entry_id: String,
    pub expected_entry_oid: String,
    pub kind: UndoKind,
    pub label: String,
    pub worktree_path: String,
    pub created_at_ms: i64,
    pub changed_at_ms: i64,
    pub status: UndoStepStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoRefEffect {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub additional_refs: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoStepsListing {
    pub entries: Vec<UndoStep>,
    pub unreadable_entries: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<shared_errors::UndoStop>,
}

impl UndoStepsListing {
    pub fn nothing_left(&self, redo: bool) -> shared_errors::UndoRejection {
        match self.stop {
            _ if redo => shared_errors::UndoRejection::NothingToRedo,
            Some(reason) => shared_errors::UndoRejection::Stopped { reason },
            None => shared_errors::UndoRejection::NothingToUndo,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UndoRequest {
    pub entry_id: Option<String>,
    pub expected_entry_oid: Option<String>,
    pub confirm_published: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoOutcome {
    pub step: UndoStep,
    pub opposite: UndoRequest,
    pub warnings: Vec<String>,
    pub kept_stash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_id: Option<String>,
}
