pub const STACK_TOGGLE: &str = "Stacks";
pub const STACK_CLOSE: &str = "Close";
pub const STACK_REFRESH: &str = "Refresh";
pub const STACK_LOADING: &str = "Loading stacks";
pub const STACK_UNAVAILABLE: &str = "Stacks cannot be read for this repository";
pub const STACK_NONE: &str = "No stacks in this repository";
pub const STACK_UNNAMED: &str = "Unnamed stack";
pub const STACK_SELECTED_MARK: &str = "Selected";
pub const STACK_BUILT_ON: &str = "Built on";
pub const STACK_TRUNK: &str = "Trunk";
pub const STACK_CANDIDATES: &str = "Discovered candidates";
pub const STACK_OPERATIONS: &str = "Unfinished operations";
pub const STACK_RESTORE_POINTS: &str = "Restore points";
pub const STACK_PREVIEW_TITLE: &str = "Restack preview";

pub const STACK_ACTION_PREVIEW: &str = "Preview restack";
pub const STACK_ACTION_APPLY: &str = "Apply restack";
pub const STACK_ACTION_DISCARD: &str = "Discard preview";
pub const STACK_ACTION_CONTINUE: &str = "Continue";
pub const STACK_ACTION_SKIP: &str = "Skip branch";
pub const STACK_ACTION_ABORT: &str = "Abort";
pub const STACK_ACTION_RESTORE: &str = "Restore";
pub const STACK_ACTION_ADOPT: &str = "Adopt";
pub const STACK_ACTION_CHECKOUT: &str = "Check out";
pub const STACK_ACTION_RENAME: &str = "Rename stack";
pub const STACK_ACTION_CREATE: &str = "Create stack";
pub const STACK_ACTION_HISTORY: &str = "Show in graph";
pub const STACK_ACTION_SHOW_COMMITS: &str = "Commits";
pub const STACK_ACTION_HIDE_COMMITS: &str = "Hide commits";
pub const STACK_REJECTED: &str = "Rejected candidates";
pub const STACK_MORE_COMMITS: &str = "Older commits are not listed";
pub const STACK_BRANCH_SEPARATOR: &str = ", ";
pub const STACK_SHORT_OID_LEN: usize = 7;
pub const STACK_ACTION_SELECT: &str = "Show";
pub const STACK_NAME_PLACEHOLDER: &str = "Stack name";
pub const STACK_TRUNK_PLACEHOLDER: &str = "Trunk branch (create)";
pub const STACK_INITIAL_PLACEHOLDER: &str = "First branch (create)";

pub const STACK_OUTCOME_IN_SYNC: &str = "In sync";
pub const STACK_OUTCOME_PARENT_MOVED: &str = "Parent moved";
pub const STACK_OUTCOME_TIP_MOVED: &str = "Tip moved outside the stack";
pub const STACK_OUTCOME_BOTH_MOVED: &str = "Parent and tip moved";
pub const STACK_OUTCOME_PARENT_MERGED: &str = "Parent merged";
pub const STACK_OUTCOME_CONFLICTED: &str = "Conflicted";
pub const STACK_OUTCOME_ORPHANED: &str = "Orphaned";
pub const STACK_OUTCOME_JOIN_BLOCKED: &str = "Join blocked";
pub const STACK_OUTCOME_UNKNOWN: &str = "Not reconciled";

pub const STACK_VERDICT_UNCHANGED: &str = "Unchanged";
pub const STACK_VERDICT_CLEAN: &str = "Clean";
pub const STACK_VERDICT_AUTO_RESOLVED: &str = "Auto-resolved";
pub const STACK_VERDICT_NEEDS_RESOLUTION: &str = "Needs resolution";
pub const STACK_VERDICT_JOIN_DIVERGED: &str = "Join tree diverged";
pub const STACK_VERDICT_BLOCKED: &str = "Blocked by upstream conflict";

pub const STACK_PR_OPEN: &str = "PR open";
pub const STACK_PR_MERGED: &str = "PR merged";
pub const STACK_PR_CLOSED: &str = "PR closed";
pub const STACK_PR_LOCKED: &str = "PR locked";
pub const STACK_PR_STALE: &str = "stale";
pub const STACK_REVIEW_APPROVED: &str = "approved";
pub const STACK_REVIEW_CHANGES: &str = "changes requested";
pub const STACK_REVIEW_REQUIRED: &str = "review required";
pub const STACK_CHECKED_OUT: &str = "checked out";

pub const STACK_UNAVAILABLE_MISSING_BRANCH: &str = "Branch is missing";
pub const STACK_UNAVAILABLE_MISSING_PARENT: &str = "Parent branch is missing";
pub const STACK_UNAVAILABLE_NO_ANCESTOR: &str = "No common ancestor with the parent";

pub const STACK_OPERATION_PLANNED: &str = "Planned";
pub const STACK_OPERATION_RUNNING: &str = "Running";
pub const STACK_OPERATION_PAUSED: &str = "Paused";
pub const STACK_OPERATION_COMPLETED: &str = "Completed";
pub const STACK_OPERATION_ABORTED: &str = "Aborted";
pub const STACK_OPERATION_FAILED: &str = "Failed";
pub const STACK_KIND_RESTACK: &str = "Restack";
pub const STACK_KIND_SUBMIT: &str = "Submit";
pub const STACK_KIND_IMPORT: &str = "Import";
pub const STACK_PAUSE_CONFLICT: &str = "conflict";
pub const STACK_PAUSE_JOIN: &str = "join tree diverged";
pub const STACK_PAUSE_CANCELLED: &str = "cancelled";

pub const STACK_RESTORE_AVAILABLE: &str = "Restore point available";
pub const STACK_RESTORE_UNAVAILABLE: &str = "Restore point unavailable";

pub const STACK_CONFIRM_APPLY_TITLE: &str = "Restack this stack?";
pub const STACK_CONFIRM_APPLY_WARNING: &str =
    "Every branch in the previewed restack is rewritten onto its parent.";
pub const STACK_CONFIRM_ABORT_TITLE: &str = "Abort this stack operation?";
pub const STACK_CONFIRM_ABORT_WARNING: &str =
    "Branches already rewritten are restored from the backup refs.";
pub const STACK_CONFIRM_RESTORE_TITLE: &str = "Restore the stack from this backup?";
pub const STACK_CONFIRM_RESTORE_WARNING: &str =
    "Every branch in the restore point is reset to its recorded commit.";

pub const STACK_REFUSAL_NO_SELECTION: &str = "Select a stack first";
pub const STACK_REFUSAL_NO_PREVIEW: &str = "Preview the restack before applying it";
pub const STACK_REFUSAL_RENAME: &str = "Enter the new stack name";
pub const STACK_REFUSAL_CREATE: &str = "Enter the stack name, trunk branch and first branch";
pub const STACK_REFUSAL_NO_PAUSE: &str = "The operation has no paused branch";
pub const STACK_REFUSAL_UNKNOWN_ROW: &str = "That row is no longer listed";

pub const JOB_LOADING_STACKS: &str = "Loading stacks";
pub const JOB_PREVIEWING_RESTACK: &str = "Previewing restack";
pub const JOB_APPLYING_RESTACK: &str = "Restacking";
pub const JOB_CONTINUING_RESTACK: &str = "Continuing restack";
pub const JOB_SKIPPING_RESTACK: &str = "Skipping restack branch";
pub const JOB_ABORTING_RESTACK: &str = "Aborting restack";
pub const JOB_RESTORING_STACK: &str = "Restoring stack backup";
pub const JOB_ADOPTING_STACK: &str = "Adopting stack";
pub const JOB_RENAMING_STACK: &str = "Renaming stack";
pub const JOB_CREATING_STACK: &str = "Creating stack";
pub const JOB_CHECKING_OUT_STACK_BRANCH: &str = "Checking out branch";

pub const STACK_LOAD_FAILED: &str = "Could not read the stacks";
pub const STACK_PREVIEW_FAILED: &str = "Could not preview the restack";
pub const STACK_APPLY_FAILED: &str = "Could not restack";
pub const STACK_CONTINUE_FAILED: &str = "Could not continue the restack";
pub const STACK_SKIP_FAILED: &str = "Could not skip the branch";
pub const STACK_ABORT_FAILED: &str = "Could not abort the restack";
pub const STACK_RESTORE_FAILED: &str = "Could not restore the stack";
pub const STACK_ADOPT_FAILED: &str = "Could not adopt the stack";
pub const STACK_RENAME_FAILED: &str = "Could not rename the stack";
pub const STACK_CREATE_FAILED: &str = "Could not create the stack";
pub const STACK_CHECKOUT_FAILED: &str = "Could not check out the branch";
pub const STACK_DONE: &str = "Stack updated";

pub fn stack_branch_count(count: usize) -> String {
    format!("{count} branches")
}

pub fn stack_diffstat(files: u32, additions: u64, deletions: u64) -> String {
    format!("{files} files +{additions} -{deletions}")
}

pub fn stack_ahead_behind(ahead: u32, behind: u32) -> String {
    format!("{ahead} ahead, {behind} behind")
}

pub fn stack_candidate_label(name: &str, branches: usize) -> String {
    format!("{name} ({})", stack_branch_count(branches))
}

pub const STACK_DETAIL_SEPARATOR: &str = " · ";
