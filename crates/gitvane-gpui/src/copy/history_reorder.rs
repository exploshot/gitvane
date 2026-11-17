pub const JOB_CHECKING_HISTORY_REORDER: &str = "Checking commit reorder";
pub const HISTORY_REORDER_CHECK_FAILED: &str = "Could not check whether commits can be reordered";
pub const HISTORY_REORDER_CHECKING: &str = "Checking which commits can be reordered\u{2026}";
pub const HISTORY_REORDER_UNAVAILABLE: &str = "Commit reorder is unavailable for this branch.";
pub const HISTORY_REORDER_NO_UPSTREAM: &str = "Set an upstream branch before reordering commits.";
pub const HISTORY_REORDER_BEHIND: &str =
    "Update this branch from its upstream before reordering commits.";
pub const HISTORY_REORDER_NO_RANGE: &str = "There are no unpublished commits to reorder.";
pub const HISTORY_REORDER_MERGE_COMMIT: &str =
    "Merge commits in the unpublished range cannot be reordered.";
pub const HISTORY_REORDER_PUBLISHED: &str =
    "This commit is already on a remote branch and cannot be reordered.";
pub const HISTORY_REORDER_BOUNDARY: &str =
    "Only commits above the upstream boundary can be reordered.";
pub const HISTORY_REORDER_RECOVERY: &str =
    "Resolve or abort the retained rebase before reordering commits.";
pub const HISTORY_REORDER_DRAFT: &str =
    "Finish or discard the open rebase plan before reordering commits.";
pub const HISTORY_REORDER_DROP: &str = "Drop on a commit to move this commit there";
pub const HISTORY_REORDER_CHANGED: &str =
    "The history changed while you were reordering. Try the reorder again.";
