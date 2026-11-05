#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MergeRecoveryRejection {
    #[error("there is no interrupted merge in this worktree")]
    NotActive,
    #[error("the interrupted merge changed; inspect merge status again")]
    Stale,
    #[error("the repository operation is incompatible with merge recovery")]
    UnsupportedState,
    #[error("merge recovery metadata is invalid")]
    InvalidMetadata,
    #[error("merge recovery would include or discard unrelated staged changes: {paths:?}")]
    UnrelatedStagedChanges { paths: Vec<String> },
    #[error("merge conflicts remain unresolved: {paths:?}")]
    UnresolvedConflicts { paths: Vec<String> },
}
