#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BranchUpstreamRejection {
    #[error("the local branch name is invalid")]
    InvalidLocalBranch,
    #[error("the target must be a full remote-tracking reference")]
    InvalidTarget,
    #[error("the local branch does not exist")]
    LocalBranchMissing,
    #[error("the remote-tracking target does not exist")]
    TargetMissing,
    #[error("the target must directly reference a commit")]
    TargetNotCommit,
    #[error("the target does not map to exactly one configured remote")]
    RemoteMappingInvalid,
    #[error("a repository operation is in progress")]
    OperationInProgress,
}
