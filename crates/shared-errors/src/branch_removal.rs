// see NGG-398: typed refusals for removing a branch and its bound worktree
// together as one action; each reason names the exact precondition that
// failed so a caller can distinguish them instead of a generic refusal.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BranchRemovalRejection {
    #[error("base ref must not be empty or contain control characters")]
    BaseRefMalformed,
    #[error("base ref '{base_ref}' does not resolve to a commit in this repository")]
    BaseRefUnresolved { base_ref: String },
    #[error("branch '{branch_name}' does not exist in this repository")]
    BranchNotFound { branch_name: String },
    #[error("branch '{branch_name}' is the base ref and cannot be removed")]
    BranchIsBaseRef { branch_name: String },
    #[error(
        "branch '{branch_name}' was classified at {observed_tip_oid} but is now at \
         {current_tip_oid}; reclassify before removing"
    )]
    ClassificationStale { branch_name: String, observed_tip_oid: String, current_tip_oid: String },
    #[error("branch '{branch_name}' is checked out in worktree '{worktree_path}'")]
    BranchCheckedOut { branch_name: String, worktree_path: String },
    #[error("worktree '{worktree_path}' bound to branch '{branch_name}' has uncommitted changes")]
    WorktreeDirty { branch_name: String, worktree_path: String },
    #[error("worktree '{worktree_path}' bound to branch '{branch_name}' is locked")]
    WorktreeLocked { branch_name: String, worktree_path: String },
    #[error("branch '{branch_name}' was classified as diverged and cannot be removed")]
    VerdictDiverged { branch_name: String },
    #[error("branch '{branch_name}' is unclassified and cannot be removed")]
    VerdictUnclassified { branch_name: String },
    // see NGG-445
    #[error(
        "branch '{branch_name}' upstream is gone but commit {commit_oid} is reachable from no \
         other ref; reclassify or push a new upstream before removing"
    )]
    GoneBranchHasUniqueContent { branch_name: String, commit_oid: String },
    #[error(
        "branch '{branch_name}' was supplied as {observed_verdict} but classifies as \
         {recomputed_verdict} at {tip_oid}; reclassify before removing"
    )]
    VerdictMismatch {
        branch_name: String,
        tip_oid: String,
        observed_verdict: BranchVerdictKind,
        recomputed_verdict: BranchVerdictKind,
    },
    #[error("no removal backup was found for branch '{branch_name}'")]
    BackupNotFound { branch_name: String },
    #[error("branch '{branch_name}' already exists and cannot be restored")]
    BranchAlreadyExists { branch_name: String },
    #[error("removal backup ref '{ref_name}' for branch '{branch_name}' is already taken")]
    BackupRefCollision { branch_name: String, ref_name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchVerdictKind {
    Fresh,
    Landed,
    Superseded,
    Gone,
    Diverged,
    Unclassified,
}

impl std::fmt::Display for BranchVerdictKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let rendered = match self {
            Self::Fresh => "fresh",
            Self::Landed => "landed",
            Self::Superseded => "superseded",
            Self::Gone => "gone",
            Self::Diverged => "diverged",
            Self::Unclassified => "unclassified",
        };
        formatter.write_str(rendered)
    }
}
