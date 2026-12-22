#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BranchIntegrationOperation {
    FastForward,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BranchIntegrationBlockReason {
    InvalidPair,
    Empty,
    CheckedOutElsewhere {
        #[serde(rename = "branchRef")]
        branch_ref: String,
        path: String,
    },
    DirtyTarget {
        paths: Vec<String>,
        omitted: usize,
    },
    DirtySource {
        paths: Vec<String>,
        omitted: usize,
    },
    MergeCommitReplay,
    RebaseCommitLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchIntegrationCandidate {
    pub target_ref: String,
    pub target_oid: String,
    pub fast_forward: bool,
    pub blocked_reason: Option<BranchIntegrationBlockReason>,
    pub rebase_reason: Option<BranchIntegrationBlockReason>,
    pub source_commit_count: u32,
    pub target_commit_count: u32,
    pub moved_commit_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchIntegrationPreview {
    pub source_ref: String,
    pub source_oid: String,
    pub candidates: Vec<BranchIntegrationCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchIntegrationRequest {
    pub source_ref: String,
    pub target_ref: String,
    pub expected_source_oid: String,
    pub expected_target_oid: String,
    pub operation: BranchIntegrationOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchIntegrationSession {
    pub request: BranchIntegrationRequest,
    pub worktree_path: String,
    pub source_worktree_path: Option<String>,
    pub pause: Option<crate::RebasePause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<crate::WorktreeUnavailableReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationLeftover {
    pub worktree_path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BranchIntegrationOutcome {
    Applied {
        operation: BranchIntegrationOperation,
        #[serde(rename = "branchRef")]
        branch_ref: String,
        #[serde(rename = "previousOid")]
        previous_oid: String,
        #[serde(rename = "resultOid")]
        result_oid: String,
        #[serde(rename = "movedCommits")]
        moved_commits: u32,
        #[serde(rename = "movedCommitIds")]
        moved_commit_ids: Vec<String>,
        #[serde(rename = "undoRef")]
        undo_ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leftover: Option<IntegrationLeftover>,
    },
    Conflicted {
        operation: BranchIntegrationOperation,
        #[serde(rename = "worktreePath")]
        worktree_path: String,
        #[serde(rename = "sourceWorktreePath")]
        source_worktree_path: Option<String>,
        pause: Option<crate::RebasePause>,
        paths: Vec<String>,
    },
    Undone {
        #[serde(rename = "branchRef")]
        branch_ref: String,
        #[serde(rename = "previousOid")]
        previous_oid: String,
        #[serde(rename = "resultOid")]
        result_oid: String,
    },
}

impl BranchIntegrationOutcome {
    pub fn leftover(&self) -> Option<&IntegrationLeftover> {
        match self {
            Self::Applied { leftover, .. } => leftover.as_ref(),
            Self::Conflicted { .. } | Self::Undone { .. } => None,
        }
    }
}
