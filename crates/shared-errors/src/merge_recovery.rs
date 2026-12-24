use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MergeRecoveryRejection {
    #[error("there is no interrupted merge in this worktree")]
    NotActive,
    #[error("the interrupted merge changed; inspect merge status again")]
    Stale,
    #[error("the repository operation is incompatible with merge recovery")]
    UnsupportedState,
    #[error(
        "GIT_INDEX_FILE selects another index ({}) than this worktree uses ({}); unset GIT_INDEX_FILE, then inspect merge status again", active.display(), expected.display()
    )]
    AlternateIndex { active: PathBuf, expected: PathBuf },
    #[error(
        "another repository operation is in progress ({operation}); finish or abort it before recovering the merge"
    )]
    IncompatibleOperation { operation: String },
    #[error("merge recovery metadata is invalid")]
    InvalidMetadata,
    #[error(
        "merge recovery would include or discard unrelated staged changes: {paths:?}; for continue, repeat --include-resolution <path> for each deliberate resolution edit; otherwise unstage the listed paths before continuing or aborting"
    )]
    UnrelatedStagedChanges { paths: Vec<String> },
    #[error(
        "resolution path is not an exact repository-relative staged path: {path:?}; stage the intended change and use its exact path with --include-resolution"
    )]
    ResolutionPathNotStaged { path: String },
    #[error("merge conflicts remain unresolved: {paths:?}")]
    UnresolvedConflicts { paths: Vec<String> },
}
