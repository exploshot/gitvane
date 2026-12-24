use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error(
    "active index {actual:?} differs from the worktree index {expected:?}; preserve the alternate index, unset GIT_INDEX_FILE, then inspect merge status and continue or abort using the worktree index"
)]
pub struct MergeRecoveryIndexPath {
    pub actual: Option<PathBuf>,
    pub expected: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MergeRecoveryRejection {
    #[error("there is no interrupted merge in this worktree")]
    NotActive,
    #[error("the interrupted merge changed; inspect merge status again")]
    Stale,
    #[error("the repository operation is incompatible with merge recovery{}", index_path.as_ref().map_or_else(String::new, |detail| format!(": {detail}")))]
    UnsupportedState { index_path: Option<MergeRecoveryIndexPath> },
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
