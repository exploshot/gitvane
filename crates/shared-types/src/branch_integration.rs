#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BranchIntegrationOperation {
    FastForward,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BranchIntegrationCandidate {
    pub target_ref: String,
    pub target_oid: String,
    pub fast_forward: bool,
    pub blocked_reason: Option<String>,
    pub rebase_reason: Option<String>,
    pub source_commit_count: u32,
    pub target_commit_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BranchIntegrationPreview {
    pub source_ref: String,
    pub source_oid: String,
    pub candidates: Vec<BranchIntegrationCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchIntegrationRequest {
    pub source_ref: String,
    pub target_ref: String,
    pub expected_source_oid: String,
    pub expected_target_oid: String,
    pub operation: BranchIntegrationOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BranchIntegrationOutcome {
    Applied {
        operation: BranchIntegrationOperation,
        branch_ref: String,
        previous_oid: String,
        result_oid: String,
        moved_commits: u32,
        undo_ref: String,
    },
    Conflicted {
        operation: BranchIntegrationOperation,
        worktree_path: String,
        source_worktree_path: Option<String>,
        paths: Vec<String>,
    },
}
