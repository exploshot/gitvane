pub const CLEANUP_HISTORY_GROUP: &str = "Run history";
pub const CLEANUP_HISTORY_DESCRIPTION: &str = "Ended runs older than this, or beyond this number, are removed. This counts for all \
     repositories.";
pub const CLEANUP_DAYS: &str = "Days to keep";
pub const CLEANUP_RUNS: &str = "Runs to keep";
pub const KEPT_GROUP: &str = "Kept worktrees";
pub const KEPT_EMPTY: &str = "No agent worktree is kept for this repository.";
pub const KEPT_OPEN: &str = "Open";
pub const KEPT_DISCARD: &str = "Discard";
pub const KEPT_DISCARD_TITLE: &str = "Discard this worktree";
pub const KEPT_DISCARD_WARNING: &str = "The worktree folder is removed. Changes that are not \
    committed are kept with the discarded changes for 14 days.";
pub const KEPT_MEASURING: &str = "Measuring size";
pub const KEPT_SIZE_UNKNOWN: &str = "Size unknown";
pub const KEPT_CHANGES: &str = "has uncommitted changes";
pub const KEPT_CLEAN: &str = "no uncommitted changes";
pub const KEPT_IN_USE: &str = "in use";
pub const JOB_LOADING_CLEANUP: &str = "Loading kept worktrees";
pub const JOB_MEASURING_KEPT: &str = "Measuring kept worktrees";
pub const JOB_DISCARDING_KEPT: &str = "Discarding the worktree";
pub const JOB_SAVING_CLEANUP: &str = "Saving the history clean-up";
pub const CLEANUP_LOAD_FAILED: &str = "Could not load the kept worktrees";
pub const CLEANUP_SAVE_FAILED: &str = "Could not save the history clean-up";
pub const KEPT_DISCARD_FAILED: &str = "The worktree was not discarded";
