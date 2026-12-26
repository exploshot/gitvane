pub const OPS_INTEGRATE: &str = "Integrate";
pub const OPS_MERGE: &str = "Merge";
pub const OPS_MERGE_FAST_FORWARD_ONLY: &str = "Fast-forward only";
pub const OPS_CHERRY_PICK: &str = "Cherry-pick";
pub const OPS_CONTINUE: &str = "Continue";
pub const OPS_SKIP: &str = "Skip";
pub const OPS_FORGET: &str = "Forget the sequence";
pub const OPS_ABORT: &str = "Abort";
pub const OPS_CONFLICTS: &str = "Conflicts";
pub const CONFLICT_CHOICES_UNREAD: &str = "Could not bring back the conflict choices";
pub const CONFLICT_CHOICES_UNSAVED: &str = "Could not keep the conflict choices";
pub const OPS_CLOSE: &str = "Close";
pub const OPS_CONFIRM: &str = "Confirm";
pub const OPS_UNDO: &str = "Undo";

pub const REFUSAL_NO_BRANCH: &str = "Select a local branch in the sidebar first";
pub const REFUSAL_NO_CURRENT_BRANCH: &str = "Check out a branch first";
pub const REFUSAL_SAME_BRANCH: &str = "The selected branch is already checked out";
pub const REFUSAL_NO_COMMIT: &str = "Select a commit in the history first";
pub const REFUSAL_NO_CANDIDATE: &str = "This branch has no integration target";
pub const REFUSAL_NO_CHOICE: &str = "Choose how to integrate first";
pub const REFUSAL_SESSION_UNAVAILABLE: &str = "The integration worktree is unavailable";
pub const REFUSAL_NO_MERGE_SESSION: &str = "The merge session could not be found";
pub const REFUSAL_UNRESOLVED: &str = "Resolve every conflicted file first";
pub const REFUSAL_EDIT_CROSSES_CONFLICT: &str =
    "Your edit reaches past this conflict; finish this block by hand";
pub const REFUSAL_INVALID_REBASE_DATE: &str = "A commit in the rebase plan has an invalid date";
pub const REFUSAL_EMPTY_REBASE: &str = "There are no commits to rebase";
pub const REFUSAL_FIRST_STEP_FOLDS: &str = "The first step cannot be squash or fixup";
pub const REFUSAL_BLANK_REWORD_MESSAGE: &str = "A reworded commit needs a message";
pub const REFUSAL_RECOVERY_UNAVAILABLE: &str = "That rebase can no longer be recovered";
pub const REFUSAL_ACTION_UNSUPPORTED: &str = "That action does not apply to the current operation";

pub const JOB_LOADING_SESSIONS: &str = "Loading integration sessions";
pub const JOB_LOADING_MOVED_COMMITS: &str = "Loading integration commits";
pub const JOB_LOADING_INTEGRATION_SETTINGS: &str = "Loading integration settings";
pub const INTEGRATION_SETTINGS_FAILED: &str = "Could not read the integration settings";
pub const JOB_PREVIEWING_INTEGRATION: &str = "Previewing integration";
pub const JOB_INTEGRATING: &str = "Integrating branches";
pub const JOB_MERGING: &str = "Merging";
pub const JOB_CHERRY_PICKING: &str = "Cherry-picking";
pub const JOB_BUILDING_REBASE: &str = "Building rebase plan";
pub const JOB_REBASING: &str = "Rebasing";
pub const JOB_CONTINUING: &str = "Continuing operation";
pub const JOB_SKIPPING: &str = "Skipping step";
pub const JOB_ABORTING: &str = "Aborting operation";
pub const JOB_FORGETTING: &str = "Forgetting the sequence";
pub const JOB_LOADING_RECOVERIES: &str = "Loading paused rebases";
pub const JOB_LOADING_CONFLICTS: &str = "Loading conflicts";
pub const JOB_RESOLVING_CONFLICTS: &str = "Resolving conflicts";

pub const SESSIONS_LOAD_FAILED: &str = "Could not load integration sessions";
pub const INTEGRATION_PREVIEW_FAILED: &str = "Could not preview the integration";
pub const INTEGRATION_FAILED: &str = "Could not integrate the branches";
pub const MERGE_FAILED: &str = "Could not merge";
pub const CHERRY_PICK_FAILED: &str = "Could not cherry-pick";
pub const REBASE_BUILD_FAILED: &str = "Could not build the rebase plan";
pub const REBASE_NOTHING_TO_REBASE: &str = "Nothing to rebase: the selected commit range is empty";
pub const REBASE_FAILED: &str = "Could not rebase";
pub const CONTINUE_FAILED: &str = "Could not continue the operation";
pub const SKIP_FAILED: &str = "Could not skip the step";
pub const ABORT_FAILED: &str = "Could not abort the operation";
pub const FORGET_FAILED: &str = "Could not forget the sequence";
pub const ABORT_KEPT_HEAD: &str =
    "The sequence is ended, but the branch was not reset: it had moved since the last step";
pub const RECOVERIES_LOAD_FAILED: &str = "Could not load paused rebases";
pub const CONFLICTS_LOAD_FAILED: &str = "Could not load the conflicts";
pub const CONFLICTS_RESOLVE_FAILED: &str = "Could not resolve the conflicts";
pub const REBASE_PAUSED: &str =
    "Rebase stopped to edit a commit: make your changes, amend or commit, then press Continue";
pub const CONFLICT_MARKERS_TITLE: &str = "Conflict markers are still there";
pub const CONFLICT_MARKERS_WARNING: &str =
    "These files still contain conflict marker lines. Go on only if they belong there.";
pub const CONFLICT_MARKERS_CONFIRM: &str = "Keep the markers";
pub const CONFLICT_MARKERS_SUBJECT: &str = "Files with marker lines";
pub const MARKED_FILES_TITLE: &str = "Marked files have changes";
pub const MARKED_FILES_WARNING: &str = "Clearing the mark makes these files show as changed again and stashes them. If the stash \
     then fails, the mark stays cleared.";
pub const MARKED_FILES_CONFIRM: &str = "Clear the mark and stash";
pub const INTEGRATION_CONFLICTED: &str = "Stopped on conflicts";
pub const INTEGRATION_APPLIED: &str = "Branches integrated";

pub const INTEGRATION_TITLE: &str = "Integrate branches";
pub const INTEGRATION_FAST_FORWARD: &str = "Fast-forward";
pub const INTEGRATION_MERGE: &str = "Merge commit";
pub const INTEGRATION_REBASE: &str = "Rebase";
pub const INTEGRATION_NOT_FAST_FORWARD: &str = "The target cannot be fast-forwarded";
pub const BLOCK_INVALID_PAIR: &str = "These branches cannot be integrated";
pub const BLOCK_EMPTY: &str = "Nothing to integrate";
pub const BLOCK_CHECKED_OUT: &str = "Checked out in another worktree";
pub const BLOCK_DIRTY_TARGET: &str = "The target has uncommitted changes";
pub const BLOCK_DIRTY_SOURCE: &str = "The source has uncommitted changes";
pub const BLOCK_MERGE_COMMIT: &str = "The range contains a merge commit";
pub const BLOCK_REBASE_LIMIT: &str = "Too many commits to rebase";

pub const SESSIONS_TITLE: &str = "Recovered integrations";
pub const RECOVERIES_TITLE: &str = "Paused rebases";
pub const SESSION_UNAVAILABLE: &str = "Worktree unavailable";
pub const SESSION_ABORT_TITLE: &str = "Abort this integration?";
pub const SESSION_ABORT_WARNING: &str = "Conflicts solved so far are discarded. The branches stay where they were before the integration.";

pub const CONFLICTS_TITLE: &str = "Resolve conflicts";
pub const CONFLICTS_EMPTY: &str = "No conflicted files";
pub const CONFLICTS_ONLY_CONTINUE: &str =
    "Every conflict is solved. Only Continue is left: press Apply resolutions.";
pub const CONFLICT_OURS: &str = "Ours";
pub const CONFLICT_THEIRS: &str = "Theirs";
pub const CONFLICT_RESULT: &str = "Result";
pub const CONFLICT_UNDECIDED: &str = "Choose a side";
const BYTES_PER_MIB: u64 = 1024 * 1024;

pub fn conflict_large_file(bytes: u64) -> String {
    format!("Large file, {} MiB: take ours or theirs", bytes.div_ceil(BYTES_PER_MIB))
}

pub fn conflict_submodule(oid: &str) -> String {
    let short: String = crate::model::short_oid(oid);
    format!("Submodule at {short}")
}

pub fn conflict_unreadable(reason: &str) -> String {
    format!("Cannot be resolved here: {reason}")
}

pub fn conflict_stored_form(driver: &str) -> String {
    format!("Shown as stored by filter {driver}: take ours or theirs")
}

pub const CONFLICT_BINARY: &str = "Binary or non-text content";
pub const CONFLICT_ABSENT: &str = "Absent on this side";
pub const CONFLICT_SIDES_UNVERIFIED: &str =
    "These hunks cannot be matched to the side files, so only whole files can be taken.";
pub const CONFLICT_SUBMIT: &str = "Apply resolutions";
pub const CONFLICT_ANCESTOR: &str = "Base";
pub const CONFLICT_SHOW_ANCESTOR: &str = "Show base";
pub const CONFLICT_HIDE_ANCESTOR: &str = "Hide base";
pub const CONFLICT_RESULT_PLACEHOLDER: &str = "Result is empty";
pub const CONFLICT_HUNKS_HEADING: &str = "Conflicts in this file";
pub const CONFLICT_NO_MARKERS: &str =
    "This file has no conflict markers. Take one side as a whole with the buttons above.";
pub const CONFLICT_STATE_UNRESOLVED: &str = "unresolved";
pub const CONFLICT_STATE_BOTH: &str = "both";
pub const CONFLICT_STATE_NEITHER: &str = "neither";
pub const CONFLICT_STATE_LINES: &str = "mixed lines";
pub const CONFLICT_STATE_EDITED: &str = "edited";
pub const CONFLICT_TAKE_BOTH_OURS_FIRST: &str = "Both, left first";
pub const CONFLICT_TAKE_BOTH_THEIRS_FIRST: &str = "Both, right first";
pub const CONFLICT_TAKE_NEITHER: &str = "Neither";
pub const CONFLICT_NEXT_OPEN: &str = "Next open conflict";
pub const CONFLICT_REDO: &str = "Redo";
pub const CONFLICTS_LEAVE_TITLE: &str = "Leave without applying?";
pub const CONFLICTS_LEAVE_WARNING: &str =
    "Your choices for these files are not saved until you apply resolutions.";
pub const CONFLICTS_LEAVE_CONFIRM: &str = "Leave anyway";
pub const CONFLICT_CHOICES_KEPT_UNAVAILABLE: &str =
    "The repository became unavailable; your conflict choices were kept for when it returns.";
pub const CONFLICT_BLANK_LINE: &str = "(blank line)";
pub const CONFLICT_REBASE_SIDES_SWAPPED: &str =
    "During a rebase the sides are swapped: your own work is on the right.";

pub const MARK_DONE: &str = "\u{2713}";
pub const REBASE_DROPPED_NOTE: &str = "removed";
pub const REBASE_FOLDS_NOTE: &str = "folds into previous";
pub const REBASE_TITLE: &str = "Rebase plan";
pub const REBASE_APPLY: &str = "Apply";
pub const REBASE_PICK: &str = "pick";
pub const REBASE_EDIT: &str = "edit";
pub const REBASE_SQUASH: &str = "squash";
pub const REBASE_FIXUP: &str = "fixup";
pub const REBASE_DROP: &str = "drop";
pub const REBASE_REWORD: &str = "reword";
pub const REBASE_MOVE_UP: &str = "Up";
pub const REBASE_MOVE_DOWN: &str = "Down";
pub const REBASE_MESSAGE_PLACEHOLDER: &str = "Commit message";
pub const REBASE_PREVIEW_TITLE: &str = "Preview";
pub const REBASE_PREVIEW_EMPTY: &str = "No commits remain after this plan";
pub const REBASE_REPLACEMENT_NOTE: &str = "A new plan was built while this draft is open";
pub const REBASE_KEEP_DRAFT: &str = "Keep draft";
pub const REBASE_REPLACE_DRAFT: &str = "Replace draft";
pub const REBASE_PREVIOUS_STEPS: &str = "Previous steps";
pub const REBASE_NEXT_STEPS: &str = "Next steps";
pub const REBASE_UPSTREAM_LABEL: &str = "Rebase onto (upstream)";
pub const REBASE_HEAD_LABEL: &str = "Last commit to include (head)";
pub const REBASE_UPSTREAM_PLACEHOLDER: &str = "Commit hash or ref to rebase onto";
pub const REBASE_HEAD_PLACEHOLDER: &str = "Commit hash or ref of the last commit";
pub const REBASE_BUILD: &str = "Build plan";
pub const REBASE_ABORT_TITLE: &str = "Abort rebase and retain edits";
pub const REBASE_ABORT_WARNING: &str = "This stops the retained rebase. Source files, branches and sequencer edits are preserved. It does not roll back published changes or delete the sequencer directory.";
pub const REBASE_ABORT_CONFIRM: &str = "Confirm abort";
pub const SEQUENCE_ABORT_TITLE: &str = "Abort and take back the applied commits?";
pub const SEQUENCE_ABORT_WARNING: &str = "The branch goes back to where the sequence started, and staged changes are lost. Forget the sequence instead to keep the branch and your files as they are.";
pub const RECOVERY_PHASE_REPLAY: &str = "Ready to resume";
pub const RECOVERY_PHASE_APPLYING: &str = "Interrupted application: inspect first";
pub const RECOVERY_PHASE_COMMITTING: &str = "Commit checkpoint";
pub const RECOVERY_PHASE_CONFLICT: &str = "Conflicts require resolution";
pub const RECOVERY_PHASE_EDIT: &str = "Paused for edits";
pub const RECOVERY_PHASE_PUBLISHING: &str = "Publication recovery: no rollback";
pub const RECOVERY_PHASE_ABORTED: &str = "Aborted: sequencer retained";
pub const INTEGRATION_MORE_COMMITS: &str = "Show more commits";
pub const INTEGRATION_COMMITS_FAILED: &str = "Could not load more integration commits";
pub const REFUSAL_EMPTY_BOUNDS: &str = "Enter an upstream and a head commit";
pub const REFUSAL_STALE_BOUNDS: &str = "Upstream or head changed; build the rebase again";

pub fn session_label(source: &str, target: &str, operation: &str) -> String {
    format!("{source} -> {target} ({operation})")
}

pub fn conflict_truncated(omitted: usize) -> String {
    super::plural(omitted, "more line not shown", "more lines not shown")
}

pub fn marked(mark: &str, label: &str) -> String {
    format!("{mark} {label}")
}

pub fn conflict_hunk_label(index: usize, state: &str) -> String {
    format!("Hunk {}: {state}", index + 1)
}

pub fn conflict_take_side(side_name: &str) -> String {
    format!("Take {side_name}")
}

pub fn conflict_take_whole(side_name: &str) -> String {
    format!("Take whole {side_name} file")
}

pub fn conflict_pick_lines(side_name: &str) -> String {
    format!("Pick lines from {side_name}")
}

pub const WHOLE_FILE: &str = "Whole file";
pub const CONFLICT_ANCESTOR_PRESENT: &str = "Common ancestor available";
pub const CONFLICT_CASE_BOTH_MODIFIED: &str = "Both modified";
pub const CONFLICT_CASE_ADD_ADD: &str = "Added on both sides";
pub const CONFLICT_CASE_MODIFY_DELETE: &str = "Modified here, deleted incoming";
pub const CONFLICT_CASE_DELETE_MODIFY: &str = "Deleted here, modified incoming";
pub const CONFLICT_DETAIL_BOTH_MODIFIED: &str =
    "Both sides changed this file after the common ancestor.";
pub const CONFLICT_DETAIL_ADD_ADD: &str =
    "There is no common ancestor. Each side added this file independently.";
pub const CONFLICT_DETAIL_MODIFY_DELETE: &str =
    "The incoming side deleted this file while this side kept changing it.";
pub const CONFLICT_DETAIL_DELETE_MODIFY: &str =
    "This side deleted this file while the incoming side kept changing it.";

pub fn conflict_progress(resolved: usize, total: usize) -> String {
    format!("{resolved} of {total} resolved")
}

pub fn rebase_summary(steps: usize, onto: &str) -> String {
    format!("{} onto {onto}", super::plural(steps, "step", "steps"))
}

pub fn integration_commits(source: u32, target: u32) -> String {
    format!("{} from source, {target} on target", super::plural(source, "commit", "commits"))
}

pub fn dirty_paths(label: &str, paths: &[String], omitted: usize) -> String {
    let listed = paths.join(", ");
    if omitted == 0 {
        format!("{label}: {listed}")
    } else {
        format!("{label}: {listed} (+{omitted})")
    }
}

pub fn checked_out_at(path: &str) -> String {
    format!("{BLOCK_CHECKED_OUT}: {path}")
}

pub fn integration_leftover(path: &str) -> String {
    format!("Integration done, but its working files at {path} were not cleaned up")
}

pub fn rebase_page(page: usize, pages: usize) -> String {
    format!("Steps page {} of {pages}", page + 1)
}

pub fn recovery_sequencer_path(path: &str) -> String {
    format!("Sequencer directory: {path}")
}

pub fn recovery_sequencer_head(oid: &str) -> String {
    format!("Sequencer head: {oid}")
}

pub fn recovery_applied(count: u32) -> String {
    format!("Applied steps: {count}")
}

pub fn recovery_stopped(oid: &str) -> String {
    format!("Stopped commit: {oid}")
}

pub fn recovery_next(index: u32) -> String {
    format!("Next step index: {index}")
}

pub fn integration_more(remaining: u32) -> String {
    format!("{} ({remaining} more)", INTEGRATION_MORE_COMMITS)
}

pub const REMOTE_CHECK_PENDING: &str = "Checking whether these commits are already on a remote…";
pub const REMOTE_CHECK_UNKNOWN: &str =
    "Could not tell whether these commits are already on a remote. You can still go on.";

pub const AMEND_NOTE_FETCH_UNKNOWN: &str = "Last fetch unknown.";

pub fn amend_note_fetched(relative: &str) -> String {
    format!("Fetched {relative}.")
}

pub const REBASE_EDITED_ESCAPE_HINT: &str =
    "Plan has edits. Use Cancel to discard them; Escape keeps the editor open.";
pub const CONFLICTS_UNRESOLVED: &str = "Unresolved conflicts";
pub const STATE_MENU: &str = "More actions";
pub const STATE_DETAIL_SEPARATOR: &str = " \u{b7} ";
pub const PALETTE_ACTION_CONTINUE: &str = "Continue the stopped operation";
pub const PALETTE_ACTION_SKIP: &str = "Skip the stopped step";
pub const PALETTE_ACTION_ABORT: &str = "Abort the stopped operation";
pub const PALETTE_ACTION_FORGET: &str = "Forget the stopped sequence";
pub const PALETTE_ACTION_CONFLICTS: &str = "Resolve conflicts";
