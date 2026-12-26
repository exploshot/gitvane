use super::DOT_SEPARATOR;
use shared_errors::{Error, StackRejection};

pub const STACK_TOGGLE: &str = "Stacks";
pub const STACK_REFRESH: &str = "Refresh";
pub const STACK_EMPTY_TITLE: &str = "No stacks yet";
pub const STACK_EMPTY_REASON: &str =
    "No native stacks or stacked branches were detected in this repository.";
pub const STACK_EMPTY_HEADING: &str = "Give related branches a path forward.";
pub const STACK_EMPTY_EXPLAINER: &str = "A stack connects branches in order from the trunk: review each branch, restack when a parent moves, and submit pull requests from one place.";
pub const STACK_EMPTY_CANDIDATES_REASON: &str =
    "Stack candidates are ready. You can also create or import a stack.";
pub const STACK_EMPTY_IMPORTABLE_REASON: &str =
    "An importable stack was detected. Review its metadata or create a native stack.";
pub const STACK_ACTION_DISMISS_IMPORT: &str = "Not now";
pub const STACK_IMPORT_HANDOFF_BANNER: &str = "Import keeps the recorded branch relationships. GitVane manages the stack after import; foreign tool metadata stays unchanged.";
pub const STACK_IMPORT_FROZEN_EXPLANATION: &str =
    "Import keeps the source tool’s Frozen label and leaves these branch refs unchanged.";
pub const STACK_CHAIN_SEPARATOR: &str = " → ";
pub const STACK_RAIL_TITLE: &str = "Stacks";
pub const STACK_BUILT_ON: &str = "Built on";
pub const STACK_CANDIDATES: &str = "Discovered stack candidates";
pub const STACK_OPERATIONS: &str = "Operations";
pub const STACK_NO_SELECTION_TITLE: &str = "No stack selected";
pub const STACK_NO_SELECTION_DETAIL: &str = "Select a stack to inspect its branches.";
pub const STACK_RECOVERY_REVIEW: &str = "Review";
pub const STACK_RECOVERY_HIDE: &str = "Hide";
pub const STACK_RECOVERY_UNFINISHED: &str = "Unfinished";
pub const STACK_RECOVERY_NEEDED: &str = "Needs recovery";
pub const STACK_ACTION_OPEN: &str = "Open";
pub const STACK_RECOVERY_STACK_MISSING: &str = "A stack that no longer exists";
pub const STACK_JOIN_READY: &str = "Join ready";
pub const STACK_SHOW_BRANCHES: &str = "Show branches";
pub const STACK_HIDE_BRANCHES: &str = "Hide branches";
pub const STACK_LANE_EXPAND: &str = "Expand";
pub const STACK_LANE_COLLAPSE: &str = "Collapse";
pub const STACK_OPERATIONS_AND_RESTORE: &str = "Operations and restore points";
pub const STACK_RESTORE_POINTS_TITLE: &str = "Restore points";
pub const STACK_PREVIEW_TITLE: &str = "Restack preview";

pub const STACK_ACTION_PREVIEW: &str = "Preview restack";
pub const STACK_ACTION_APPLY: &str = "Apply restack";
pub const STACK_ACTION_CHECK_UPSTREAM: &str = "Check upstream merges";
pub const STACK_ACTION_SUBMIT_SUBTREE: &str = "Preview subtree submission";
pub const STACK_ACTION_SUBMIT: &str = "Submit";
pub const STACK_ACTION_REPARENT: &str = "Reparent";
pub const STACK_ACTION_DISMISS: &str = "Dismiss";
pub const STACK_SUBMISSION_TITLE: &str = "Submission preview";
pub const STACK_UPSTREAM_REVIEW: &str = "Review commits";
pub const STACK_UPSTREAM_HIDE: &str = "Hide commits";
pub const STACK_MERGE_MATCHED_COLUMNS: &[&str] = &["Branch commit", "Upstream commit"];
pub const STACK_MERGE_UNMATCHED_COLUMNS: &[&str] = &["Unmatched commits"];
pub const STACK_UPSTREAM_REVIEW_TITLE: &str = "Upstream merge commits";

pub const STACK_UPSTREAM_NONE: &str = "No upstream merges found";
pub const STACK_UPSTREAM_INCOMPLETE: &str = "The upstream merge check could not cover every branch";
pub const STACK_SUBMIT_REJECTED: &str = "The submission was rejected";
pub const STACK_SUBMIT_UNCERTAIN: &str =
    "The submission may have partly completed; recover it from the unfinished operations";
pub const STACK_SUBMIT_NATIVE_STACK: &str = "native stack";
pub const STACK_SUBMIT_LEASE_REJECTED: &str = "remote branch moved";
pub const STACK_SUBMIT_PROVIDER_REJECTED: &str = "provider refused";
pub const STACK_ACTION_RECOVER: &str = "Recover submission";
pub const JOB_RECOVERING_SUBMISSION: &str = "Recovering submission";
pub const STACK_RECOVER_FAILED: &str = "Could not recover the submission";
pub const STACK_RECOVERED: &str = "Submission recovered";
pub const STACK_ADOPT_BIND_WARNING: &str = "Stack adopted, pull requests not linked";
pub const STACK_CREDENTIAL_WARNING: &str = "Warning during stack submission";
pub const STACK_CONFIRM_IMPORT_TITLE: &str = "Import these stacks?";
pub const STACK_CONFIRM_IMPORT_WARNING: &str = "Branches moved into an imported stack leave their existing stack, and a stack left empty is removed.";
pub const STACK_IMPORT_UNVERIFIED: &str = "Some imported branches could not be verified";
pub const STACK_CONFIRM_SUBMIT_TITLE: &str = "Submit these branches?";
pub const STACK_CONFIRM_SUBMIT_WARNING: &str =
    "Every listed branch is pushed to the remote and its pull request is created or updated.";
pub const JOB_PREVIEWING_SUBMISSION: &str = "Previewing submission";
pub const JOB_SUBMITTING_STACK: &str = "Submitting stack";
pub const JOB_CHECKING_UPSTREAM: &str = "Checking upstream merges";
pub const JOB_REPARENTING_STACK: &str = "Reparenting stack";
pub const STACK_SUBMISSION_PREVIEW_FAILED: &str = "Could not preview the submission";
pub const STACK_SUBMIT_FAILED: &str = "Could not submit the stack";
pub const STACK_UPSTREAM_CHECK_FAILED: &str = "Could not check for upstream merges";
pub const STACK_REPARENT_FAILED: &str = "Could not reparent the stack";
pub const STACK_ACTION_DISCARD: &str = "Discard preview";
pub const STACK_ACTION_CONTINUE: &str = "Continue";
pub const STACK_ACTION_SKIP: &str = "Skip branch";
pub const STACK_ACTION_ABORT: &str = "Abort";
pub const STACK_ACTION_RESTORE: &str = "Undo restack";
pub const STACK_ACTION_REFRESH_CHECKOUT: &str = "Refresh the stale worktree";
pub const STACK_CONFIRM_REFRESH_WARNING: &str = "Discard the files in that worktree and put it back on its branch? Uncommitted work there is lost.";
pub const STACK_CONFIRM_REFRESH: &str = "Discard and refresh";
pub const STACK_TRUNK_UNAVAILABLE: &str =
    "Trunk branch unavailable. Restore the branch or refresh the repository.";
pub const STACK_REPOSITORY_UNAVAILABLE: &str =
    "Repository unavailable. Refresh or reopen it to see stacks.";
pub const STACK_ACTION_ADOPT: &str = "Adopt stack";
pub const STACK_ACTION_ADOPT_INTO: &str = "Update saved stack";
pub const STACK_ACTION_ADD: &str = "Add to stack";
pub const STACK_CANDIDATE_MAX_ADOPT_OVERLAPS: usize = 1;
pub const STACK_ACTION_CHECKOUT: &str = "Check out";
pub const STACK_ACTION_CHECKOUT_REMOTE: &str = "Check out tip";
pub const STACK_REMOTE_LOAD_FAILED: &str = "Remote stacks unavailable";
pub const STACK_REMOTE_NOTICE_GROUP: &str = "stack-remote-notice";
pub const STACK_REMOTE_CODE_UNLINKED: &str = "unlinked";
pub const STACK_REMOTE_CODE_AMBIGUOUS: &str = "ambiguous-remotes";
pub const STACK_REMOTE_CODE_NOT_SYNCED: &str = "cache-not-synced";
pub const STACK_REMOTE_CODE_INCOMPLETE: &str = "cache-incomplete";
pub const STACK_REMOTE_CODE_FAILED: &str = "failed";
pub const STACK_REMOTE_AMBIGUOUS: &str =
    "Several remotes point at different provider repositories, so remote stacks are not shown.";
pub const STACK_REMOTE_NOT_SYNCED: &str =
    "Pull requests of this repository have not been synced yet, so remote stacks are not shown.";
pub const STACK_REMOTE_INCOMPLETE: &str =
    "The synced pull request list is incomplete, so some remote stacks may be missing.";
pub const STACK_ACTION_REVIEW_MERGE: &str = "Review upstream merge";
pub const STACK_ACTION_ADOPT_TIP: &str = "Adopt tip";
pub const STACK_ACTION_OPEN_DIFF: &str = "Diff";
pub const STACK_ACTION_OPEN_PR: &str = "Open PR";
pub const STACK_ACTION_PREVIEW_SUBMISSION: &str = "Preview submit";
pub const STACK_ACTION_COPY_NAME: &str = "Copy name";
pub const STACK_NO_PR: &str = "No pull request";
pub const STACK_NO_PULL_REQUEST_YET: &str = "No pull request yet";
pub const STACK_CI_NONE: &str = "No checks";
pub const STACK_CI_PENDING: &str = "Queued";
pub const STACK_CI_UNKNOWN: &str = "Unknown";
pub const STACK_YOU_ARE_HERE: &str = "You are here";
pub const STACK_PR_UNAVAILABLE: &str = "PR unavailable";
pub const STACK_ACTION_RENAME: &str = "Rename stack";
pub const STACK_ACTION_CREATE: &str = "Create stack";
pub const STACK_ACTION_PLAN: &str = "Plan a PR stack";
pub const STACK_FORM_SAVE_NAME: &str = "Save name";
pub const STACK_ACTION_HISTORY: &str = "Show in graph";
pub const STACK_ACTION_SHOW_COMMITS: &str = "Commits";
pub const STACK_ACTION_HIDE_COMMITS: &str = "Hide commits";
pub const STACK_ATTENTION_TITLE: &str = "Needs attention";
pub const STACK_IMPORT_REVIEW: &str = "Import preview";
pub const STACK_ACTION_KEEP_EXISTING: &str = "Keep in existing stack";
pub const STACK_ACTION_KEEP_IMPORTED: &str = "Move to imported stack";
pub const STACK_MEMBERSHIP_EXISTING: &str = "Stays in its existing stack";
pub const STACK_MEMBERSHIP_IMPORTED: &str = "Moves to the imported stack";
pub const STACK_IMPORTS: &str = "Import from another stack tool";
pub const STACK_ACTION_IMPORT: &str = "Import";
pub const STACK_TOOL_GH_STACK: &str = "gh-stack";
pub const STACK_TOOL_GRAPHITE: &str = "Graphite";
pub const STACK_TOOL_GIT_BUTLER: &str = "GitButler";
pub const JOB_IMPORTING_STACKS: &str = "Importing stacks";
pub const JOB_DETECTING_STACK_IMPORTS: &str = "Detecting importable stacks";
pub const STACK_IMPORT_FAILED: &str = "Could not import the stacks";
pub const STACK_IMPORT_UNSUPPORTED: &str = "A stack tool version cannot be imported";
pub const STACK_IMPORT_DETECT_FAILED: &str = "Could not look for importable stacks";
pub const STACK_REJECTED: &str = "Rejected candidates";
pub const STACK_MORE_COMMITS: &str = "Older commits are not listed";
pub const STACK_NAME_PLACEHOLDER: &str = "Stack name";

pub const STACK_OUTCOME_IN_SYNC: &str = "On its parent";
pub const STACK_OUTCOME_PARENT_MOVED: &str = "Needs restack";
pub const STACK_OUTCOME_TIP_MOVED: &str = "Tip moved externally";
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

pub const STACK_RESTORE_BRANCHES_SLUG: &str = "branches";
pub const STACK_RESTORE_EMPTY: &str = "No restore points yet.";
pub const STACK_RESTORE_NOT_LOADED: &str = "Restore points have not loaded.";
pub const STACK_TIMELINE_NOTE: &str = "Restore points are saved before restack operations.";
pub const STACK_RAIL_FOOTER: &str = "Stacks keep related branches in order from trunk to tip. Select a stack to inspect its branches.";
pub const STACK_CONFIRM_REFRESH_CANCEL: &str = "Leave the worktree alone";

pub const STACK_NO_NATIVE_STACKS: &str = "0 native stacks in this repository";

pub fn stack_failure(summary: &'static str, error: &Error) -> String {
    let Error::Stack { reason } = error else { return summary.to_owned() };
    match reason {
        StackRejection::StackSubmissionRemoteAhead { branch_name, .. } => format!(
            "{summary}: the remote has commits on {branch_name} that your branch does not have. Fetch and add them first."
        ),
        StackRejection::StackSubmissionAmbiguousChangeRequest { branch_name } => format!(
            "{summary}: {branch_name} has more than one open pull request. Close the extra one first."
        ),
        StackRejection::StackSubmissionBaseUnavailable { branch_name } => format!(
            "{summary}: {branch_name}, the branch below this stack, is not published. Push it or open its pull request first."
        ),
        _ => summary.to_owned(),
    }
}

pub fn stack_checkouts_refreshed(count: usize) -> String {
    match count {
        1 => "1 worktree put back on its branch.".to_owned(),
        _ => format!("{count} worktrees put back on their branches."),
    }
}
pub const STACK_RESTORE_REMOVED_STACK: &str = "a stack that no longer exists";
pub const STACK_REFUSED_INVALID_REF: &str =
    "A saved restore ref has an invalid name and cannot be used.";
pub const STACK_REFUSED_OPERATION_UNAVAILABLE: &str =
    "The operation journal is gone, so this restore point cannot be safely replayed.";
pub const STACK_REFUSED_STACK_UNAVAILABLE: &str =
    "The stack was deleted, so this restore point cannot be replayed.";
pub const STACK_REFUSED_OPERATION_MISMATCH: &str =
    "The operation no longer matches this stack restore point.";
pub const STACK_REFUSED_OPERATION_UNFINISHED: &str =
    "This restack did not finish, so its restore point cannot be replayed.";
pub const STACK_REFUSED_OPERATION_IN_FLIGHT: &str =
    "Another stack operation is running; finish it before restoring.";
pub const STACK_REFUSED_STACK_CHANGED: &str = "Stack changed";
pub const STACK_REFUSED_POINT_MISSING: &str = "A branch in this stack has no restore ref.";
pub const STACK_REFUSED_BRANCH_MISSING: &str = "A branch in this stack no longer exists.";
pub const STACK_REFUSED_TIP_DIVERGED: &str =
    "A branch moved after this restack; restoring it would discard work.";
pub const STACK_REFUSED_CHECKOUT_STALE: &str =
    "A worktree still holds the restacked files of a branch this restore already moved back.";
pub const STACK_REFUSED_CHECKOUT_STALE_UNREFRESHABLE: &str = "The main or current worktree still holds the restacked files of a branch this restore moved back. Check that branch out again there to refresh it.";
pub const STACK_REFUSED_CHECKOUT_MISSING: &str = "A branch in this restore point is checked out in a locked worktree whose directory is missing. Restore or unlock that worktree first.";
pub const STACK_REFUSED_ALREADY_APPLIED: &str = "This restore point has already been applied.";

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
pub const STACK_REFUSAL_NO_PAUSE: &str = "The operation has no paused branch";
pub const STACK_REFUSAL_NO_SUBMISSION: &str = "Preview the submission before submitting it";
pub const STACK_REFUSAL_NO_UPSTREAM: &str = "No upstream merge is waiting to be applied";
pub const STACK_REFUSAL_NO_DIFF: &str = "The branch has no diff to open";
pub const STACK_REFUSAL_NO_ADOPTABLE_TIP: &str = "The branch tip cannot be adopted";
pub const STACK_REFUSAL_NO_IMPORTABLE: &str = "No importable local stack was found.";
pub const STACK_REFUSAL_NO_PR: &str = "The branch has no pull request";
pub const STACK_REFUSAL_UNKNOWN_ROW: &str = "That row is no longer listed";
pub const STACK_REFUSAL_AMBIGUOUS_ADOPT: &str = "This stack overlaps more than one saved stack";

pub const JOB_LOADING_STACKS: &str = "Loading stacks";
pub const JOB_PREVIEWING_RESTACK: &str = "Previewing restack";
pub const JOB_APPLYING_RESTACK: &str = "Restacking";
pub const JOB_CONTINUING_RESTACK: &str = "Continuing restack";
pub const JOB_SKIPPING_RESTACK: &str = "Skipping restack branch";
pub const JOB_STARTING_CONFLICT_AGENT: &str = "Starting conflict agent";
pub const JOB_ABORTING_RESTACK: &str = "Aborting restack";
pub const JOB_RESTORING_STACK: &str = "Restoring stack backup";
pub const JOB_REFRESHING_CHECKOUT: &str = "Refreshing stale worktree";
pub const JOB_ADOPTING_STACK: &str = "Adopting stack";
pub const JOB_RENAMING_STACK: &str = "Renaming stack";
pub const JOB_CREATING_STACK: &str = "Creating stack";
pub const JOB_LOADING_STACK_PLAN: &str = "Loading draft plan";
pub const JOB_SAVING_STACK_PLAN: &str = "Saving draft plan";
pub const JOB_DISCARDING_STACK_PLAN: &str = "Discarding draft plan";
pub const JOB_CHECKING_OUT_STACK_BRANCH: &str = "Checking out branch";
pub const JOB_ADOPTING_TIP: &str = "Adopting the branch tip";

pub const STACK_LOAD_FAILED: &str = "Could not read the stacks";
pub const STACK_PREVIEW_FAILED: &str = "Could not preview the restack";
pub const STACK_APPLY_FAILED: &str = "Could not restack";
pub const STACK_CONTINUE_FAILED: &str = "Could not continue the restack";
pub const STACK_SKIP_FAILED: &str = "Could not skip the branch";
pub const STACK_CONFLICT_AGENT_FAILED: &str = "Could not start the conflict agent";
pub const STACK_CONFLICT_AGENT_STARTED: &str = "Conflict agent started";
pub const STACK_ABORT_FAILED: &str = "Could not abort the restack";
pub const STACK_REFRESH_CHECKOUT_FAILED: &str = "Checkout refresh stopped.";
pub const STACK_RESTORE_FAILED: &str = "Could not restore the stack";
pub const STACK_ADOPT_FAILED: &str = "Could not adopt the stack";
pub const STACK_RENAME_FAILED: &str = "Could not rename the stack";
pub const STACK_CREATE_FAILED: &str = "Could not create the stack";
pub const STACK_CHECKOUT_FAILED: &str = "Could not check out the branch";
pub const STACK_ADOPT_TIP_FAILED: &str = "Could not adopt the branch tip";
pub const STACK_DONE: &str = "Stack updated";

pub fn stack_restore_label(stack: &str) -> String {
    format!("Before restack \u{b7} {stack}")
}

pub fn stack_restore_untimed_label(id: &str, stack: &str) -> String {
    format!("Before restack \u{b7} {id} \u{b7} {stack}")
}

pub fn stack_restore_timed_label(age: &str, stack: &str) -> String {
    format!("Before restack \u{b7} {age} \u{b7} {stack}")
}

pub fn stack_restore_removed_stack(first: &str, others: usize) -> String {
    match others {
        0 => format!("removed stack with {first}"),
        _ => format!("removed stack with {first} and {others} more"),
    }
}

pub fn stack_restore_show_branches(count: usize) -> String {
    format!("Show {}", stack_branch_count(count))
}

pub fn stack_recovery_count(count: usize) -> String {
    super::plural(count, "stack operation needs recovery.", "stack operations need recovery.")
}

pub fn stack_folded(count: usize) -> String {
    format!("+{count} folded")
}

pub fn stack_reparented(child: &str, base: &str) -> String {
    format!("{child} now sits on {base} in this stack. Preview a restack to move its commits.")
}

pub fn stack_branch_count(count: usize) -> String {
    super::plural(count, "branch", "branches")
}

pub fn stack_upstream_merged(upstream: &str, child: &str, parent: &str) -> String {
    format!("{upstream} merged upstream: reparent {child} off {parent}")
}

pub fn stack_restack_layers(count: usize) -> String {
    format!("Restack {}", super::plural(count, "layer", "layers"))
}

pub fn stack_restack_alert(count: usize) -> String {
    format!(
        "Needs restack. {} A restore point is saved first.",
        super::plural(count, "layer is behind its parent.", "layers are behind their parent.")
    )
}

pub fn stack_ci_count(passed: i64, failed: i64, cancelled: Option<i64>, pending: i64) -> String {
    let settled = cancelled.into_iter().fold(passed + failed, i64::saturating_add);
    let total = settled + pending;
    match (failed, cancelled, pending) {
        (0, None | Some(0), 0) => format!("{passed}/{total} passed"),
        (0, Some(cancelled), 0) => format!("{cancelled}/{total} cancelled"),
        (failed, _, 0) => format!("{failed}/{total} failed"),
        _ => format!("{settled}/{total} running"),
    }
}

pub fn stack_more_pull_requests(count: usize) -> String {
    format!("+{count}")
}

pub fn stack_layers_on(count: usize, trunk: &str) -> String {
    format!("{} on {trunk}", super::plural(count, "layer", "layers"))
}

pub fn stack_overview_count(count: usize, label: &str) -> String {
    format!("{count} {label}")
}

pub fn stack_provenance_discovered(provider: &str) -> String {
    format!("Discovered from {provider}")
}

pub fn stack_built_on(trunk: &str, count: usize, fork: Option<&str>) -> String {
    let base = format!("Built on {trunk}{DOT_SEPARATOR}{}", stack_branch_count(count));
    match fork {
        Some(fork) => format!("{base}{DOT_SEPARATOR}fork point {fork}"),
        None => base,
    }
}

pub fn stack_updated(relative: &str) -> String {
    format!("Updated {relative}")
}

pub fn stack_pull_request_chip(number: u64) -> String {
    format!("#{number}")
}

pub fn stack_pull_request_line(number: u64) -> String {
    format!("Pull request #{number}")
}

pub fn stack_ahead_behind_compact(ahead: u32, behind: u32) -> String {
    format!("+{ahead} / \u{2212}{behind}")
}

pub fn stack_operation_chip(kind: &str, state: &str) -> String {
    format!("{kind}{DOT_SEPARATOR}{state}")
}

pub fn stack_diffstat(files: u32, additions: u64, deletions: u64) -> String {
    format!("{} +{additions} -{deletions}", super::plural(files, "file", "files"))
}

pub fn stack_ahead_behind(ahead: u32, behind: u32) -> String {
    format!("{ahead} ahead, {behind} behind")
}

pub fn stack_empty_import_sources() -> String {
    format!(
        "Import reads {STACK_TOOL_GRAPHITE}, {STACK_TOOL_GH_STACK} and {STACK_TOOL_GIT_BUTLER} metadata. Chains of local branches are detected automatically."
    )
}

pub fn stack_import_label(tool: shared_types::ForeignStackTool) -> String {
    format!("{STACK_IMPORTS}: {}", stack_tool_name(tool))
}

fn stack_tool_name(tool: shared_types::ForeignStackTool) -> &'static str {
    match tool {
        shared_types::ForeignStackTool::GhStack => STACK_TOOL_GH_STACK,
        shared_types::ForeignStackTool::Graphite => STACK_TOOL_GRAPHITE,
        shared_types::ForeignStackTool::GitButler => STACK_TOOL_GIT_BUTLER,
    }
}

pub fn stack_import_binding(branch: &str, number: u64) -> String {
    format!("{branch} → #{number}")
}

pub fn stack_import_unsupported(tool: shared_types::ForeignStackTool, found: &str) -> String {
    format!("This {} version ({found}) cannot be imported.", stack_tool_name(tool))
}

pub fn stack_import_heading(tool: shared_types::ForeignStackTool) -> String {
    format!("Import your {} stack", stack_tool_name(tool))
}

pub fn stack_import_handoff(tool: shared_types::ForeignStackTool) -> String {
    let name = stack_tool_name(tool);
    format!(
        "Now managed by GitVane; {name} metadata was left unchanged; further {name} changes are not picked up."
    )
}

pub fn stack_import_stacks(count: usize) -> String {
    format!("{} to import", stack_count(count))
}

pub fn stack_import_frozen(count: usize) -> String {
    let noun = if count == 1 { "branch" } else { "branches" };
    format!("{count} {noun} frozen by the foreign tool. {STACK_IMPORT_FROZEN_EXPLANATION}")
}

pub fn stack_import_membership_note(count: usize) -> String {
    let subject = if count == 1 {
        "This branch is".to_owned()
    } else {
        format!("These {count} branches are")
    };
    format!("{subject} already in a GitVane stack. Choose which membership to keep.")
}

pub fn stack_membership_detail(keep: &str, existing: &str, imported: &str) -> String {
    format!("{keep} (existing: {existing}, imported: {imported})")
}

pub fn stack_remote_detail(count: usize) -> String {
    format!("Remote only: {}", super::plural(count, "open pull request", "open pull requests"))
}

pub fn stack_candidate_overlap(names: &str) -> String {
    format!("Overlaps saved stack: {names}")
}

pub const STACK_MODE_NATIVE: &str = "Layers";
pub const STACK_MODE_TREE: &str = "Tree";
pub const STACK_MODE_OVERVIEW: &str = "Overview";
pub const STACK_PROVENANCE_NATIVE: &str = "Native";
pub const STACK_PROVENANCE_IMPORTED: &str = "Imported";
pub const STACK_SYNC_BEHIND_MAIN: &str = "Behind main";
pub const STACK_ACTION_SUBMIT_STACK: &str = "Submit stack";
pub const STACK_ACTION_SUBMIT_MORE: &str = "Submit\u{2026}";
pub const STACK_MENU_TOOLTIP: &str = "More stack actions";
pub const STACK_NEVER_REFRESHED: &str = "Waiting for first refresh";
pub const STACK_COLUMN_LANE: &str = "Graph";
pub const STACK_COLUMN_NUMBER: &str = "#";
pub const STACK_COLUMN_BRANCH: &str = "Branch";
pub const STACK_COLUMN_STATE: &str = "State";
pub const STACK_COLUMN_LAYER: &str = "Layer";
pub const STACK_COLUMN_PULL_REQUEST: &str = "Pull request";
pub const STACK_COLUMN_CI: &str = "CI";
pub const STACK_COLUMN_SYNC: &str = "Against parent";
pub const STACK_DETAILS_TITLE: &str = "Branch details";
pub const STACK_FIELD_STATE: &str = "State";
pub const STACK_FIELD_FROZEN: &str = "Frozen";
pub const STACK_FROZEN_VALUE: &str = "Frozen by the foreign tool";
pub const STACK_FIELD_PARENT: &str = "Parent";
pub const STACK_FIELD_FORK_POINT: &str = "Fork point";
pub const STACK_FIELD_TIP: &str = "Tip";
pub const STACK_FIELD_CHILDREN: &str = "Children";
pub const STACK_FIELD_DESCENDANTS: &str = "Descendants";
pub const STACK_FIELD_BASE: &str = "PR base";
pub const STACK_FIELD_AHEAD_BEHIND: &str = "Ahead / behind parent";
pub const STACK_ACTION_RESTACK_SUBTREE: &str = "Restack subtree";
pub const STACK_WALK_PREVIOUS: &str = "Previous";
pub const STACK_WALK_NEXT: &str = "Next";
pub const JOB_PREVIEWING_SUBTREE_RESTACK: &str = "Previewing subtree restack";

pub fn stack_import_subject(label: &str, imported: usize, moved: &[&str]) -> String {
    match moved.is_empty() {
        true => format!("{label}: {}", stack_count(imported)),
        false => format!("{label}: {}, moves {}", stack_count(imported), moved.join(", ")),
    }
}

fn stack_count(count: usize) -> String {
    super::plural(count, "stack", "stacks")
}

pub fn stack_import_issue(
    branch: &str,
    number: u64,
    reason: shared_types::StackImportVerificationReason,
) -> String {
    use shared_types::StackImportVerificationReason as Reason;
    let label = match reason {
        Reason::NoRemote => "no remote",
        Reason::UnsupportedRemote => "unsupported remote",
        Reason::NoMatchingAccount => "no matching account",
        Reason::NoMatchingRepository => "no matching repository",
        Reason::NoMatchingRequest => "no matching request",
        Reason::BaseMismatch => "base mismatch",
        Reason::Ambiguous => "ambiguous",
        Reason::ProviderUnavailable => "provider unavailable",
        Reason::RateLimited => "rate limited",
        Reason::Unauthorized => "unauthorized",
        Reason::Forbidden => "forbidden",
        Reason::ServerError => "server error",
        Reason::NotFound => "not found",
    };
    format!("{branch} #{number}: {label}")
}

pub fn stack_submission_rejected_detail(
    first: &str,
    inconsistent: &[u64],
    unattempted: &[&str],
) -> String {
    let mut parts = vec![format!("first rejection: {first}")];
    if !inconsistent.is_empty() {
        let numbers: Vec<String> = inconsistent.iter().map(|number| format!("#{number}")).collect();
        parts.push(format!("inconsistent bindings: {}", numbers.join(", ")));
    }
    if !unattempted.is_empty() {
        parts.push(format!("not attempted: {}", unattempted.join(", ")));
    }
    parts.join("; ")
}

pub fn stack_submission_uncertain_detail(
    uncertain: &str,
    confirmed: &[&str],
    unattempted: &[&str],
) -> String {
    let mut parts = vec![format!("uncertain: {uncertain}")];
    if !confirmed.is_empty() {
        parts.push(format!("confirmed: {}", confirmed.join(", ")));
    }
    if !unattempted.is_empty() {
        parts.push(format!("not attempted: {}", unattempted.join(", ")));
    }
    parts.join("; ")
}

pub const STACK_SUBMIT_UNCERTAIN_GUIDANCE: &str =
    "Check remote branches and pull requests before retrying. Delivery has not been confirmed.";

pub const STACK_PAUSES: &str = "Paused branches";
pub const STACK_PAUSE_DETAIL: &str = "Pause detail";
pub const STACK_STEPS: &str = "Last operation steps";
pub const STACK_CLEAN_UP_SECTION: &str = "Restack leftovers";
pub const STACK_ACTION_CLEAN_UP: &str = "Clean up";
pub const STACK_ACTION_SELECT_PAUSE: &str = "Select";
pub const STACK_ACTION_RESOLVE: &str = "Resolve conflicts";
pub const STACK_ACTION_RESOLVE_WITH_AGENT: &str = "Resolve with agent";
pub const STACK_ACTION_ACCEPT_PROPOSAL: &str = "Accept proposal";
pub const STACK_ACTION_REJECT_PROPOSAL: &str = "Reject proposal";
pub const STACK_CONFLICT_AGENT_ENTRY: &str = "Conflict agent";
pub const STACK_CONFLICT_AGENT_UNAVAILABLE: &str =
    "No signed-in model account is eligible to run the conflict agent.";
pub const STACK_CONFLICT_AGENT_RUNNING: &str = "The agent is resolving this conflict.";
pub const STACK_AGENT_PROPOSAL: &str = "Agent proposal";
pub const STACK_AGENT_OURS: &str = "keep ours";
pub const STACK_AGENT_THEIRS: &str = "keep theirs";
pub const STACK_REFUSAL_NO_AGENT_PROPOSAL: &str = "The agent has not proposed a resolution yet";
pub const JOB_CHECKING_CONFLICT_AGENT: &str = "Checking the conflict agent";
pub const JOB_FOLLOWING_CONFLICT_AGENT: &str = "Conflict agent resolving";
pub const JOB_ACCEPTING_AGENT_PROPOSAL: &str = "Applying the agent proposal";
pub const JOB_REJECTING_AGENT_PROPOSAL: &str = "Discarding the agent proposal";
pub const STACK_CONFLICT_AGENT_CHECK_FAILED: &str = "Could not check the conflict agent";
pub const STACK_CONFLICT_AGENT_RUN_FAILED: &str = "The conflict agent did not finish";
pub const STACK_AGENT_ACCEPT_FAILED: &str = "Could not apply the agent proposal";
pub const STACK_AGENT_REJECT_FAILED: &str = "Could not discard the agent proposal";
pub const STACK_REFUSAL_NO_WORKTREE: &str = "The paused branch has no usable worktree";
pub const STACK_PAUSE_DIVERGED_EXPLAINER: &str = "The original merge deliberately left this content out. Restore the exclusion here before continuing, or continue to accept the rebuilt merge.";
pub const STACK_PAUSE_SELECTED_MARK: &str = "› ";
pub const STACK_PAUSE_WORKTREE: &str = "Worktree";
pub const STACK_PAUSE_CONFLICTED: &str = "Conflicted paths";
pub const STACK_PAUSE_DIVERGED: &str = "Rebuilding this merge would change its content";
pub const STACK_PAUSE_BLOCKED: &str = "Blocked descendants";
pub const STACK_ANCHOR_DECLINE: &str =
    "Paused by a rewritten upstream, not by a plain content conflict";
pub const STACK_ANCHOR_REPARENT_NEXT: &str = "The parent has fully landed on the trunk, so reparenting this branch onto the merged upstream avoids replaying it against a rewritten base.";
pub const STACK_ANCHOR_NO_REPARENT: &str = "Reparenting onto the merged upstream is not offered here, because the parent has not fully landed on the trunk. Land the rest of it, then restack.";
pub const STACK_STEP_OUTSIDE_SUBTREE: &str = "Outside subtree";
pub const STACK_OPERATION_FAILED_LINE: &str = "A stack operation failed";
pub const STACK_TIER_REPLAYED: &str = "Replayed";
pub const STACK_TIER_AUTO_RESOLVED: &str = "Auto-resolved";
pub const STACK_TIER_STRUCTURAL: &str = "Structurally merged";
pub const STACK_STEP_PENDING: &str = "Pending";
pub const STACK_STEP_DISPATCHING: &str = "Dispatching";
pub const STACK_STEP_APPLIED: &str = "Applied";
pub const STACK_STEP_NOT_APPLIED: &str = "Not applied";
pub const STACK_STEP_DIVERGED: &str = "Diverged";
pub const STACK_STEP_UNCERTAIN: &str = "Uncertain";
pub const STACK_STEP_ROLLED_BACK: &str = "Rolled back";
pub const STACK_STEP_SKIPPED: &str = "Skipped";
pub const STACK_STEP_REF_UPDATE: &str = "Update ref";
pub const STACK_STEP_PUSH: &str = "Push";
pub const STACK_STEP_RETARGET_BASE: &str = "Retarget base";
pub const STACK_STEP_RECORD_IMPORT: &str = "Record import";
pub const STACK_STEP_LEASE_PUSH: &str = "Lease push";
pub const STACK_STEP_CREATE_PR: &str = "Create PR";
pub const STACK_STEP_RETARGET_PR_BASE: &str = "Retarget PR base";
pub const STACK_STEP_UNSTACK_PR: &str = "Unstack PR";
pub const STACK_STEP_ADD_NATIVE: &str = "Add to native stack";
pub const STACK_STEP_CREATE_NATIVE: &str = "Create native stack";

pub fn stack_anchor_decline(
    verdict: shared_types::StackSyntheticAnchorVerdict,
    merge_base: &str,
) -> Option<String> {
    use shared_types::StackSyntheticAnchorVerdict as Verdict;
    match verdict {
        Verdict::DeclinedUpstreamPartiallyMerged => Some(format!(
            "Part of the parent branch was squashed or rebased onto the trunk and part of it was not, so the graph merge base ({merge_base}) no longer describes where this branch forked. GitVane declined to replay against a recovered anchor that would have discarded the parent commits still waiting to land, and fell back to a commit-by-commit replay. The conflicts come from that upstream rewrite."
        )),
        Verdict::DeclinedUpstreamRebaseMerged => Some(format!(
            "The parent branch landed on the trunk through a rebase, so the graph merge base ({merge_base}) no longer describes where this branch forked. GitVane could not prove a safe content-equivalent anchor and fell back to a commit-by-commit replay. The conflicts come from that upstream rewrite."
        )),
        Verdict::DeclinedForkPatchUnpaired => Some(format!(
            "The parent branch landed on the trunk, but this branch's fork commit has no content-equivalent commit there, so the graph merge base ({merge_base}) cannot be replaced safely. GitVane declined the recovered anchor and fell back to a commit-by-commit replay. The conflicts come from that upstream rewrite."
        )),
        Verdict::Recovered | Verdict::Unrecorded => None,
    }
}

pub const STACK_COLLAPSE_BADGE: &str = "Parent rewritten";
pub const STACK_ANCHOR_DECLINED_BADGE: &str = "Anchor declined";
pub const STACK_GRAPH_TITLE: &str = "Restack shape";
pub const STACK_GRAPH_BEFORE: &str = "Before this restack";
pub const STACK_GRAPH_AFTER: &str = "After this restack";
pub const STACK_GRAPH_UNRESOLVED_LEGEND: &str =
    "Hollow nodes have no resolved position in this restack.";
pub const STACK_GRAPH_JOIN_LEGEND: &str = "Join lists a second parent merged into the branch.";
pub const STACK_PROJECTION_TITLE: &str = "Provider projection";
pub const STACK_PROJECTION_NATIVE: &str = "Native chains";
pub const STACK_PROJECTION_BASE: &str = "Base chains";
pub const STACK_PROVIDER_ACTIONS_TITLE: &str = "Provider actions";
const STACK_GRAPH_RESOLVED_NODE: &str = "\u{25cf}";
const STACK_GRAPH_UNRESOLVED_NODE: &str = "\u{25cb}";

pub fn stack_collapse_state(verdict: &str, badge: &str) -> String {
    format!("{verdict} \u{b7} {badge}")
}

pub fn stack_collapse_line(branch: &str, badge: &str, explainer: &str) -> String {
    format!("{branch}: {badge} \u{2014} {explainer}")
}

pub fn stack_collapse_explainer(
    verdict: shared_types::StackSyntheticAnchorVerdict,
    merge_base: &str,
    recovered_anchor: Option<&str>,
) -> String {
    if let Some(declined) = stack_anchor_decline(verdict, merge_base) {
        return declined;
    }
    match (verdict, recovered_anchor) {
        (shared_types::StackSyntheticAnchorVerdict::Recovered, Some(anchor)) => format!(
            "The parent branch was squashed or rebased, so the graph merge base ({merge_base}) no longer matches what this branch actually forked from. GitVane replayed against the recovered content-equivalent commit ({anchor}) instead."
        ),
        _ => format!(
            "The parent branch was rewritten and the graph merge base ({merge_base}) no longer matches what this branch forked from, but GitVane could not recover a reliable replacement. Review this restack carefully."
        ),
    }
}

pub fn stack_graph_label(branch: &str, unresolved: bool, joins: &[&str]) -> String {
    let node = match unresolved {
        true => STACK_GRAPH_UNRESOLVED_NODE,
        false => STACK_GRAPH_RESOLVED_NODE,
    };
    match joins.is_empty() {
        true => format!("{node} {branch}"),
        false => format!("{node} {branch} (also merges {})", joins.join(", ")),
    }
}

pub fn stack_chain_line(label: &str, chain: &[String]) -> String {
    format!("{label}: {}", chain.join(STACK_CHAIN_SEPARATOR))
}

pub fn stack_submission_action(action: &shared_types::StackSubmissionAction) -> String {
    use shared_types::StackSubmissionAction as Action;
    match action {
        Action::LeasePush { layer, .. } => format!("Push {}", layer.branch_name),
        Action::CreateChangeRequest { branch_name, target_branch, .. } => {
            format!("Create PR for {branch_name} targeting {target_branch}")
        }
        Action::RetargetBase { branch_name, .. } => format!("Retarget {branch_name}"),
        Action::UnstackPullRequest { branch_name, .. } => {
            format!("Remove {branch_name} from its native stack")
        }
        Action::AddToNativeStack { branch_name, .. } => {
            format!("Add {branch_name} to its native stack")
        }
        Action::CreateNativeStack { .. } => STACK_STEP_CREATE_NATIVE.to_owned(),
    }
}

pub const GIT_LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
pub const STACK_VALUE_MISSING: &str = "\u{2014}";
pub const STACK_PREVIEW_UNCHANGED: &str = "unchanged";
pub const STACK_PREVIEW_CONFLICTS: &str = "Some nodes need you before this restack can finish";
pub const STACK_PREVIEW_NOTHING: &str = "Nothing to restack: the stack already matches its bases";
pub const STACK_NEXT_STEPS_TITLE: &str = "Next step: push and retarget";
pub const STACK_NEXT_STEPS_NONE: &str =
    "No pushes or provider retargets are needed after this restack";
pub const STACK_REMOTE_ABSENT: &str = "Absent on remote";
pub const STACK_REMOTE_UNAVAILABLE: &str = "Remote tip unavailable";
pub const STACK_MERGE_KIND_COMMIT: &str = "Merge commit";
pub const STACK_MERGE_KIND_REBASE: &str = "Rebase";
pub const STACK_MERGE_KIND_SQUASH: &str = "Squash";
pub const STACK_ACTION_CONTINUE_SCAN: &str = "Check the rest";
pub const STACK_PREVIEW_COLUMNS: &[&str] =
    &[STACK_COLUMN_NUMBER, STACK_COLUMN_BRANCH, "Parent", "Before", "After", STACK_COLUMN_STATE];
pub const STACK_SUBMISSION_COLUMNS: &[&str] = &[
    STACK_COLUMN_NUMBER,
    STACK_COLUMN_BRANCH,
    "Local tip",
    "Lease fence",
    "Observed remote tip",
    "PR base",
];

pub fn stack_preview_moving(count: usize) -> String {
    super::plural(count, "ref move", "ref moves")
}

pub fn stack_preview_verdict(label: &str, count: usize) -> String {
    format!("{label}: {count}")
}

pub fn stack_provisional_oid(oid: &str) -> String {
    format!("{oid} (provisional, holds conflict markers)")
}

pub fn stack_preview_leaving(branch: &str) -> String {
    format!("{branch} is merged and leaves the stack")
}

pub const STACK_ACTION_LAND: &str = "Land stack";
pub const STACK_REFUSAL_LANDING_WAITING: &str = "A landing is still waiting. Open its stack and \
    press Stop landing before you start another";
pub const STACK_ACTION_STOP_LANDING: &str = "Stop landing";
pub const STACK_ACTION_FORGET_LANDING: &str = "Forget landing";
pub const STACK_LAND_REMEMBERED: &str = "A stack landing is not finished";
pub const STACK_RECALL_FAILED: &str = "Could not read a remembered stack landing";
pub const STACK_FORGET_LANDING_FAILED: &str = "Could not forget the stack landing";
pub const JOB_RECALLING_LANDINGS: &str = "Reading stack landings";
pub const JOB_FORGETTING_LANDING: &str = "Forgetting the stack landing";
pub const STACK_LANDING_STOPPED_HERE: &str = "Landing stopped. A pull request already in the merge \
    queue stays there";
pub const STACK_LANDING_STOPPED_BY_DEQUEUE: &str = "Landing stopped, because its pull request is \
    being taken out of the merge queue";
pub const STACK_LAND_UNDER_WAY_NOTE: &str = "A landing is under way: its lowest layer is already in \
    the merge queue. Confirm to carry on from it.";
pub const JOB_READING_QUEUED_LAYER: &str = "Reading the queued pull request";
pub const STACK_READ_LAYER_FAILED: &str = "Could not read the queued pull request";
pub const STACK_ACTION_CONTINUE_LAND: &str = "Continue landing";
pub const STACK_ACTION_CONFIRM_LAND: &str = "Land";
pub const STACK_LAND_TITLE: &str = "Land this stack?";
pub const STACK_LAND_QUEUE_NOTE: &str = "The trunk requires a merge queue. One layer is queued \
    from the bottom: it leaves the native stack, its base moves to the trunk and the queue \
    merges it. Continue landing after it merged.";
pub const STACK_LAND_CONTAINED_NOTE: &str = "The trunk already holds these branches. Their open \
    pull requests are closed out from the bottom up.";
pub const JOB_PREVIEWING_LAND: &str = "Previewing stack landing";
pub const JOB_LANDING_STACK: &str = "Landing the stack";
pub const STACK_LAND_PREVIEW_FAILED: &str = "Could not preview landing the stack";
pub const STACK_LAND_FAILED: &str = "Could not land the stack";
pub const STACK_LAND_STOPPED: &str = "Landing the stack stopped";
pub const STACK_LAND_MERGED: &str = "Merged";
pub const STACK_LAND_CLOSED: &str = "Closed";
pub const STACK_LAND_NOT_MERGED: &str = "Not merged";
pub const STACK_LAND_UNCERTAIN: &str = "Uncertain";
pub const STACK_LAND_PENDING: &str = "Waiting";
pub const STACK_LAND_STOPPED_CHIP: &str = "Stopped";
pub const STACK_LAND_UNSTACK: &str = "leaves the native stack";
pub const STACK_LAND_ENQUEUE: &str = "joins the merge queue";
pub const STACK_LAND_CLOSE: &str = "is closed";
pub const STACK_LAND_NO_WRITES: &str = "No pull request is changed";
pub const STACK_ACTION_MARK_MERGED: &str = "Mark as merged";
pub const STACK_CONFIRM_MARK_MERGED_TITLE: &str = "Mark this layer as merged?";
pub const STACK_CONFIRM_MARK_MERGED_WARNING: &str = "Only do this if the trunk already has this \
    change. The layer leaves the stack and the next restack replays the layers above without it.";
pub const JOB_MARKING_MERGED: &str = "Marking the layer as merged";
pub const STACK_MARK_MERGED_FAILED: &str = "Could not mark the layer as merged";

pub fn stack_land_queued(position: Option<i64>) -> String {
    match position {
        Some(position) => format!("Queued, place {position}"),
        None => "Queued".to_owned(),
    }
}

pub fn stack_land_number(number: u64) -> String {
    format!("#{number}")
}

pub fn stack_land_retarget(trunk: &str) -> String {
    format!("moves its base to {trunk}")
}

pub fn stack_land_subject(repository: &str, stack: &str) -> String {
    format!("{repository}: {stack}")
}

pub fn stack_land_later(action: &str) -> String {
    format!("{action}, after the layer below")
}

pub fn stack_land_stop(reason: &str) -> String {
    format!("Then it stops: {reason}")
}

pub fn stack_mark_merged_subject(branch: &str, head: &str, trunk: &str) -> String {
    format!("{branch}, merged at commit {head} into {trunk}")
}

pub fn stack_land_target(trunk: &str) -> String {
    format!("Onto {trunk}. Landing cannot be undone here.")
}

pub fn stack_push_step(branch: &str) -> String {
    format!("Push {branch} to its remote")
}

pub fn stack_retarget_step(branch: &str, target: &str) -> String {
    format!(
        "Update the pull request base of {branch} to {target} in its provider (not automated yet)"
    )
}

pub fn stack_merge_summary(kind: &str, matched: usize, unmatched: usize) -> String {
    format!(
        "Merge kind: {kind}{DOT_SEPARATOR}{matched} matched{DOT_SEPARATOR}{unmatched} unmatched"
    )
}

pub fn stack_agent_resolution(path: &str, choice: &str) -> String {
    format!("{path}: {choice}")
}

pub fn stack_agent_merged(path: &str, bytes: usize) -> String {
    format!("{path}: merged content, {}", super::plural(bytes, "byte", "bytes"))
}

pub fn stack_pause_diverged_detail(paths: &str) -> String {
    format!("{STACK_PAUSE_DIVERGED_EXPLAINER} {paths}")
}

pub fn stack_trunk_key(stack_id: &str, trunk: &str) -> String {
    format!("{stack_id}\u{1f}{trunk}")
}

pub const STACK_PLAN_DRAFT_ROW: &str = "Draft plan";
pub const STACK_PLAN_SAVED_BADGE: &str = "Saved draft";
pub const STACK_PLAN_BACK: &str = "Back to stacks";
pub const STACK_PLAN_DISCARD: &str = "Discard";
pub const STACK_PLAN_NAME_LABEL: &str = "Stack name";
pub const STACK_PLAN_BRANCH_LABEL: &str = "Branch name";
pub const STACK_PLAN_BRANCH_PLACEHOLDER: &str = "feature/branch-name";
pub const STACK_PLAN_TITLE_LABEL: &str = "Pull request title";
pub const STACK_PLAN_TITLE_PLACEHOLDER: &str = "Defaults to the branch name";
pub const STACK_PLAN_ADD_LAYER: &str = "Add layer";
pub const STACK_PLAN_MOVE_UP: &str = "Move layer up";
pub const STACK_PLAN_MOVE_DOWN: &str = "Move layer down";
pub const STACK_PLAN_REMOVE_LAYER: &str = "Remove layer";
pub const STACK_PLAN_SOURCE_EXISTING: &str = "Existing branch";
pub const STACK_PLAN_SOURCE_COMMITS: &str = "Commits";
pub const STACK_PLAN_SOURCE_EMPTY: &str = "New empty branch";
pub const STACK_PLAN_PICK_BRANCH: &str = "Choose a branch";
pub const STACK_PLAN_PICK_COMMITS: &str = "Newest commits";
pub const STACK_PLAN_READY: &str = "Ready";
pub const STACK_PLAN_NEEDS_ATTENTION: &str = "Needs attention";
pub const STACK_PLAN_NOT_READY: &str = "Resolve the layers that need attention";
pub const STACK_PLAN_DISCARD_TITLE: &str = "Discard the draft plan?";
pub const STACK_PLAN_DISCARD_WARNING: &str =
    "The planned layers are deleted. No branch in the repository changes.";
pub const STACK_PLAN_DISCARD_SUBJECT: &str = "Draft plan";
pub const STACK_PLAN_LAST_LAYER: &str = "A plan needs at least one layer";
pub const STACK_PLAN_NO_REPOSITORY: &str = "Open a repository to plan a stack";
pub const STACK_PLAN_LOAD_FAILED: &str = "Could not read the draft plan";
pub const STACK_PLAN_SAVE_FAILED: &str = "Could not save the draft plan";
pub const STACK_PLAN_DISCARD_FAILED: &str = "Could not discard the draft plan";

pub fn stack_plan_layer_label(number: usize) -> String {
    format!("Layer {number}")
}

pub fn stack_plan_base_label(base: &str) -> String {
    format!("Based on {base}")
}

pub fn stack_anchor_next(explanation: &str, next: &str) -> String {
    format!("{explanation} {next}")
}

pub fn stack_candidate_addition(parent: &str) -> String {
    format!("Adds 1 branch on {parent}")
}
pub const STACK_ACTION_OPEN_STACK: &str = "Open stack";
pub const BRANCHES_KEPT_OLD: &str = "Other branches still have the old commits";
pub const BRANCHES_ABOVE_FAILED: &str = "Could not check the branches built on this one";
