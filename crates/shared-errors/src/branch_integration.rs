#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BranchIntegrationRejection {
    #[error("source and target must be distinct local branches")]
    InvalidPair,
    #[error("{branch_ref} changed since the drop preview")]
    Stale { branch_ref: String },
    #[error("{target_ref} is not a strict ancestor of {source_ref}")]
    NonFastForward { source_ref: String, target_ref: String },
    #[error(
        "{branch_ref} is checked out in another worktree: {path}; to move it, run gv reset <branch> <rev> --mode hard --expected-oid <current tip>"
    )]
    CheckedOutElsewhere { branch_ref: String, path: String },
    #[error("target worktree has local changes: {} ({omitted} additional paths omitted)", .paths.join(", "))]
    DirtyTarget { paths: Vec<String>, omitted: usize },
    #[error("source worktree has local changes: {} ({omitted} additional paths omitted)", .paths.join(", "))]
    DirtySource { paths: Vec<String>, omitted: usize },
    #[error("branch reference is locked: {branch_ref}")]
    Locked { branch_ref: String },
    #[error("rebasing merge commits is unsupported")]
    MergeCommitReplay,
    #[error("integration has no commits to move")]
    Empty,
}
