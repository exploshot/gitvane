use super::plural;

pub const MENU_SELECT_COMMIT: &str = "Select commit";
pub const MENU_DELETE_REMOTE_BRANCH: &str = "Delete remote branch";
pub const MENU_REASON_REMOTE_DELETE: &str =
    "This remote branch cannot be deleted: its remote, name or tip is unknown.";
pub const JOB_DELETING_REMOTE_BRANCH: &str = "Deleting remote branch";
pub const REMOTE_DELETE_FAILED: &str = "Could not delete the remote branch";
pub const CONFIRM_WARNING_DELETE_REMOTE_BRANCH: &str = "The branch is deleted on the remote for everyone; commits only it holds can become unreachable.";

pub fn batch_item_failed(failure: &str, name: &str) -> String {
    format!("{failure}: {name}")
}

pub fn batch_failed(failure: &str, count: usize) -> String {
    format!("{failure} ({count})")
}

pub fn remote_branch_deleted(remote: &str, branch: &str) -> String {
    format!("Deleted {branch} on {remote}")
}
pub const MENU_REBASE_FROM_HERE: &str = "Rebase interactively from here\u{2026}";

pub const MENU_COMPARE_WORKDIR: &str = "Compare commit against working directory";
pub const MENU_APPLY_PATCH: &str = "Apply patch";
pub const MENU_PASTE_PATCH: &str = "Paste patch";
pub const MENU_START_PULL_REQUEST: &str = "Start a pull request";
pub const MENU_VIEW_PULL_REQUEST: &str = "View pull request";
pub const MENU_VIEW_PULL_REQUEST_CHANGES: &str = "View pull request changes";
pub const MENU_OPEN_PULL_REQUEST_IN_BROWSER: &str = "Open pull request in browser";
pub const MENU_CREATE_PATCH: &str = "Create patch from commit (copy)";
pub const MENU_CHECKOUT: &str = "Checkout";
pub const MENU_CHECKOUT_COMMIT: &str = "Checkout this commit (detached HEAD)";
pub const MENU_MERGE_INTO_CURRENT: &str = "Merge into current";
pub const MENU_MERGE_FAST_FORWARD_ONLY: &str = "Merge into current (fast-forward only)";
pub const MENU_REBASE_CURRENT_ONTO: &str = "Rebase current onto";
pub const MENU_RENAME_BRANCH: &str = "Rename branch";
pub const MENU_DELETE_TAG: &str = "Delete tag";
pub const MENU_SET_UPSTREAM: &str = "Set upstream";
pub const MENU_PUSH: &str = "Push";
pub const MENU_PULL: &str = "Pull";
pub const MENU_CREATE_TAG: &str = "Create tag here";
pub const MENU_CREATE_BRANCH: &str = "Create branch here";
pub const MENU_COPY_NAME: &str = "Copy name";
pub const MENU_COPY_SHA: &str = "Copy commit SHA";
pub const MENU_REVERT: &str = "Revert commit";
pub const MENU_RESET_CURRENT: &str = "Reset current branch to this commit";
pub const MENU_RESET_MODE_SOFT: &str = "Soft (keep changes staged)";
pub const MENU_RESET_MODE_MIXED: &str = "Mixed (keep changes unstaged)";
pub const MENU_RESET_MODE_HARD: &str = "Hard (discard all changes)";
pub const RESET_MODE_HEADING: &str = "Reset to this commit how?";
pub const MENU_RESET_SOFT: &str = "Reset current branch to this commit (soft)";
pub const MENU_RESET_MIXED: &str = "Reset current branch to this commit (mixed)";
pub const MENU_RESET_HARD: &str = "Reset current branch to this commit (hard)";
pub const MENU_CREATE_WORKTREE: &str = "Create worktree from this commit";
pub const MENU_CREATE_ANNOTATED_TAG: &str = "Create annotated tag here";
pub const MENU_EDIT_MESSAGE: &str = "Edit commit message";
pub const MENU_DROP_COMMIT: &str = "Drop commit";
pub const MENU_MOVE_DOWN: &str = "Move commit down";
pub const MENU_MOVE_UP: &str = "Move commit up";
pub const MENU_APPLY_STASH: &str = "Apply stash";
pub const MENU_POP_STASH: &str = "Pop stash";
pub const MENU_DROP_STASH: &str = "Drop stash";
pub const MENU_OPEN_DIFF: &str = "Open diff";
pub const MENU_OPEN_ISSUE: &str = "Open issue";
pub const MENU_COPY_KEY: &str = "Copy key";
pub const MENU_COPY_PATH: &str = "Copy path";
pub const MENU_OPEN_DEFAULT: &str = "Open in default program";
pub const MENU_REVEAL_FILE: &str = "Reveal in file manager";
pub const MENU_PURGE_HISTORY: &str = "Purge from history...";
pub const MENU_ADD_NOTE: &str = "Add note...";
pub const MENU_FILE_NOTES: &str = "Notes...";

pub fn menu_file_notes(count: usize) -> String {
    format!("Notes ({count})...")
}
pub fn menu_discard_files(count: usize) -> String {
    format!("Discard {count} files")
}

pub const DISCARD_CHANGES_TITLE: &str = "Discard changes";

pub fn menu_copy_paths(count: usize) -> String {
    format!("Copy {count} paths")
}

pub fn menu_stash_untracked(count: usize) -> String {
    format!("Stash {count} files, untracked included")
}

pub fn menu_on_files(verb: &str, count: usize) -> String {
    format!("{verb} {count} files")
}

pub fn selected_files(count: usize) -> String {
    format!("{count} files")
}

pub fn not_discarded(new: usize, staged: usize, conflicted: usize) -> Option<String> {
    let kinds = [
        (new, "new file", "new files"),
        (staged, "staged change", "staged changes"),
        (conflicted, "conflicted file", "conflicted files"),
    ];
    let named: Vec<String> = kinds
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, one, many)| format!("{count} {}", if count == 1 { one } else { many }))
        .collect();
    (!named.is_empty()).then(|| format!("Not discarded: {}.", named.join(", ")))
}
pub const MENU_INSPECT_WORKTREE: &str = "Inspect worktree";
pub const MENU_OPEN_WORKTREE_TAB: &str = "Open worktree in new tab";
pub const MENU_OPEN_WORKTREE_TERMINAL: &str = "Open terminal";
pub const MENU_COMPARE_WORKTREE: &str = "Compare WIP with ref";
pub const MENU_RUN_AGENT_HERE: &str = "Run agent here...";
pub const MENU_REMOVE_WORKTREE: &str = "Remove worktree";
pub const MENU_REMOVE_WORKTREE_WITH_BRANCH: &str = "Remove worktree and delete branch";
pub const MENU_STAGE_FILE: &str = "Stage";
pub const MENU_UNSTAGE_FILE: &str = "Unstage";
pub const MENU_RESTORE_FILE: &str = "Restore";
pub const MENU_STASH_FILES: &str = "Stash";
pub const MENU_STASH_UNTRACKED_FILES: &str = "Stash with untracked files";
pub const MENU_IGNORE_FILE: &str = "Ignore";
pub const MENU_REASON_WORKTREE_REMOVAL: &str =
    "This worktree cannot be removed while it is current or locked.";
pub const MENU_REASON_WORKTREE_NO_BRANCH: &str = "This worktree has no branch to delete.";
pub const WORKDIR_FILE_FAILED: &str = "Could not open the file";
pub const MENU_REASON_CURRENT_BRANCH: &str = "This is the current branch";
pub const MENU_REASON_NOT_CURRENT_BRANCH: &str = "Only the current branch";
pub const MENU_REASON_NO_CURRENT_BRANCH: &str = "No current branch";
pub const MENU_REASON_NOT_LINEAR: &str = "Needs a single-parent commit";
pub const MENU_REASON_ROOT_COMMIT: &str = "A root commit has no parent";
pub const MENU_REASON_OUTSIDE_HEAD: &str =
    "This commit is not reachable from the current checked-out branch.";
pub const MENU_REASON_INSPECTING: &str = "Checking availability";
pub const MENU_REASON_INSPECT_FAILED: &str = "Availability could not be checked";
pub const MENU_REASON_NO_NEWER_NEIGHBOR: &str = "There is no newer commit to move above";
pub const MENU_REASON_NO_OLDER_NEIGHBOR: &str = "There is no older commit to move below";
pub const CONTEXT_INSPECT_FAILED: &str = "Could not check the commit";
pub const CONTEXT_REBASE_CHECK_FAILED: &str = "Could not check whether the rebase can run";
pub const MENU_PIN_TO_LEFT: &str = "Pin to left";
pub const MENU_UNPIN_FROM_LEFT: &str = "Unpin from left";
pub const MENU_HIDE_REF: &str = "Hide";
pub const MENU_SHOW_REF: &str = "Show in graph";
pub const MENU_SOLO_REF: &str = "Solo";
pub const MENU_UNSOLO_REF: &str = "Stop showing only this branch";
pub const MENU_REASON_NO_REF: &str = "Needs a branch or tag on this commit";
pub const GRAPH_VIEW_LOAD_FAILED: &str = "Could not restore the graph pin and filter";
pub const GRAPH_FILTER_SAVE_FAILED: &str = "Could not save the graph filter";
pub const PINNED_REF_SAVE_FAILED: &str = "Could not save the pinned graph reference";
pub const MENU_REASON_NO_REMOTE: &str = "Add a remote first: a pull request needs one";
pub const MENU_REASON_PULL_REQUESTS_UNAVAILABLE: &str = "Pull requests are not loaded";
pub const MENU_REASON_NO_REMOTE_BRANCH: &str =
    "Push first: a pull request needs a remote branch on this commit";
pub const MENU_REASON_MERGE_IN_RANGE: &str =
    "A merge commit lies between here and the current branch";
pub const MENU_REASON_MERGE_COMMIT: &str = "A merge commit cannot be cherry-picked";
pub const PICK_DETACHED_TARGET: &str = "the detached HEAD";
pub const CONFIRM_WARNING_CHERRY_PICK: &str = "The commits are applied oldest first.";

pub fn menu_cherry_pick(count: usize) -> String {
    format!("Cherry-pick {count} commits")
}

pub fn pick_heading(count: usize, target: &str) -> String {
    format!("Cherry-pick {count} commits onto {target}")
}

pub fn pick_merges(names: &str) -> String {
    format!("Merge commits cannot be cherry-picked: {names}")
}

pub fn named_picks(names: &[String], limit: usize, separator: &str) -> String {
    let shown = names.iter().take(limit).cloned().collect::<Vec<_>>().join(separator);
    match names.len().checked_sub(limit).filter(|rest| *rest > 0) {
        Some(rest) => format!("{shown}{separator}and {rest} more"),
        None => shown,
    }
}

pub const PROMPT_RENAME: &str = "New branch name";
pub const PROMPT_CREATE_TAG: &str = "Tag name";
pub const PROMPT_SET_UPSTREAM: &str = "Remote-tracking reference";
pub const PROMPT_TAG_ANNOTATION: &str = "Tag annotation";
pub const PROMPT_WORKTREE_NAME: &str = "Worktree name";
pub const PROMPT_WORKTREE_PATH: &str = "Worktree path";
pub const PROMPT_COMPARE_TARGET: &str = "Target branch, tag, or SHA";
pub const PROMPT_EDIT_MESSAGE: &str = "Commit message";
pub const PROMPT_PASTE_PATCH: &str = "Patch text";
pub const PROMPT_SUBMIT: &str = "Apply";

pub const JOB_CONTEXT_CHECKOUT: &str = "Checking out";
pub const JOB_CONTEXT_RENAME: &str = "Renaming branch";
pub const JOB_CONTEXT_DELETE: &str = "Deleting";
pub const JOB_CONTEXT_UPSTREAM: &str = "Setting upstream";
pub const JOB_CONTEXT_TAG: &str = "Creating tag";
pub const JOB_CONTEXT_REVERT: &str = "Reverting";
pub const JOB_CONTEXT_RESET: &str = "Resetting";
pub const JOB_CONTEXT_WORKTREE: &str = "Adding worktree";
pub const JOB_CONTEXT_HISTORY_EDIT: &str = "Rewriting history";
pub const JOB_CONTEXT_STASH: &str = "Popping stash";

pub const JOB_APPLYING_PATCH: &str = "Applying patch";
pub const JOB_STARTING_PULL_REQUEST: &str = "Starting pull request";
pub const JOB_OPENING_PULL_REQUEST: &str = "Opening pull request";
pub const JOB_CREATING_PATCH: &str = "Creating patch";
pub const PATCH_APPLY_FAILED: &str = "Could not apply the patch";
pub const PATCH_CREATE_FAILED: &str = "Could not create the patch";
pub const PATCH_READ_FAILED: &str = "Could not read the patch file";
pub const PATCH_COPIED: &str = "Patch copied to the clipboard";

pub fn workdir_compare_subject(sha: &str) -> String {
    format!("{sha}..{WORKDIR_COMPARE_LABEL}")
}

pub use workdir_compare_subject as worktree_wip_subject;

const WORKDIR_COMPARE_LABEL: &str = "working directory";

pub const CHECKOUT_FAILED: &str = "Could not check out";
pub const RENAME_FAILED: &str = "Could not rename the branch";
pub const DELETE_FAILED: &str = "Could not delete";
pub const UPSTREAM_FAILED: &str = "Could not set the upstream";
pub const TAG_FAILED: &str = "Could not create the tag";
pub const REVERT_FAILED: &str = "Could not revert the commit";
pub const RESET_FAILED: &str = "Could not reset the branch";
pub const HISTORY_EDIT_FAILED: &str = "Could not rewrite the history";
pub const STASH_POP_FAILED: &str = "Could not pop the stash";

pub const MAINLINE_HEADING: &str = "Revert against which parent?";
pub const CONFIRM_ACTION: &str = "Confirm";
pub const CONFIRM_WARNING_DELETE_BRANCH: &str =
    "The branch is deleted; commits only it holds can become unreachable.";
pub const CONFIRM_WARNING_DELETE_TAG: &str =
    "The tag is deleted here only. If a remote has it too, the next fetch brings it back.";
pub const TAG_DELETE_AT_REMOTE: &str = "Delete at the remote too";
pub const TAG_DELETE_AT_REMOTE_TITLE: &str = "Delete the tag at the remote?";
pub const TAG_DELETE_AT_REMOTE_WARNING: &str = "The tag is deleted on the remote for everyone.";
pub const JOB_CHECKING_TAG: &str = "Looking for the tag at the remote";
pub const TAG_REMOTE_CHECK_FAILED: &str = "Could not look for the tag at the remote";
pub const JOB_DELETING_REMOTE_TAG: &str = "Deleting the tag at the remote";
pub const REMOTE_TAG_DELETE_FAILED: &str = "Could not delete the tag at the remote";

pub fn tag_at_remote_subject(remote: &str, tag: &str, object: &str, local: Option<&str>) -> String {
    match local {
        Some(local) => format!(
            "{tag} at {remote} is another object ({object}) than the one deleted here ({local})"
        ),
        None => format!("{tag} at {remote}"),
    }
}

pub fn tag_still_at_remote(tag: &str, remote: &str) -> String {
    format!("Tag {tag} is still at {remote} and comes back with the next fetch.")
}
pub const CONFIRM_WARNING_RESET_HARD: &str = super::discard::DISCARD_RESET_WARNING;
pub const CONFIRM_WARNING_DROP_COMMIT: &str = "History is rewritten without this commit.";
pub const CONFIRM_WARNING_REVERT: &str = "A new commit is created that undoes this commit.";
pub const CONFIRM_WARNING_RESTORE_FILE: &str = super::discard::DISCARD_FILE_WARNING;
pub const CONFIRM_WARNING_DROP_STASH: &str = super::management::DROP_STASH_WARNING;
pub const CONFIRM_WARNING_MOVE_COMMIT: &str =
    "This commit may already be on a remote. Moving it rewrites published history.";

pub fn parent_choice(number: usize, short_sha: &str, summary: Option<&str>) -> String {
    match summary {
        Some(summary) => format!("{number}. {short_sha} {summary}"),
        None => format!("{number}. {short_sha}"),
    }
}

pub fn confirm_commit_subject(short_sha: &str, summary: &str) -> String {
    format!("{short_sha} {summary}")
}

pub fn confirm_mainline_subject(subject: &str, mainline: u32) -> String {
    format!("{subject} (parent {mainline})")
}

pub const REFUSAL_EMPTY_NAME: &str = "Enter a name first";
pub const PULL_REQUEST_START_FAILED: &str = "Could not start the pull request";
pub const REFUSAL_ROOT_REVERT: &str = "A root commit has no parent to revert onto";
pub const REFUSAL_INVALID_MAINLINE: &str = "That is not a parent number of this merge commit";
pub const REFUSAL_COMMIT_UNKNOWN: &str = "That commit is outside the loaded history";
pub const REFUSAL_STASH_GONE: &str = "The selected stash no longer exists";
pub const REFUSAL_TARGET_CHANGED: &str = "The repository changed; open the menu again";
pub const REFUSAL_DROP_BUSY: &str = "Another repository command is running";
pub const REFUSAL_DROP_SAME_BRANCH: &str = "Choose a different source and target branch";
pub const REFUSAL_DROP_NO_BRANCH: &str = "This worktree has no branch to integrate";
pub const REFUSAL_DROP_DETACHED: &str = "Check out a branch before integrating branches";
pub const REFUSAL_DROP_REMOTE_NOT_CURRENT: &str =
    "Only the current branch can be dropped onto a remote branch";

pub const MENU_EXPAND_ALL_FOLDERS: &str = "Expand all";
pub const MENU_COLLAPSE_ALL_FOLDERS: &str = "Collapse all";
pub const MENU_COPY_FOLDER_PREFIX: &str = "Copy folder prefix";
pub const MENU_FETCH_REMOTE: &str = "Fetch";
pub const MENU_COPY_REMOTE_URL: &str = "Copy URL";
pub const MENU_EDIT_REMOTE: &str = "Edit remote";
pub const MENU_REMOVE_REMOTE: &str = "Remove remote";
pub const MENU_DELETE_FOLDER_BRANCHES: &str = "Delete local branches in folder";
pub const MENU_DELETE_FOLDER_REMOTE_BRANCHES: &str = "Delete remote branches in folder";
pub const MENU_REASON_FOLDER_NOTHING_DELETABLE: &str = "No branch in this folder can be deleted";

pub fn menu_delete_folder_branches(count: usize) -> String {
    format!("Delete {} in folder", plural(count, "branch", "branches"))
}

pub fn menu_delete_folder_remote_branches(count: usize) -> String {
    format!("Delete {} on remote in folder", plural(count, "branch", "branches"))
}

pub fn folder_subject(
    prefix: &str,
    count: usize,
    remote: Option<&str>,
    skipped: usize,
    unmerged: usize,
) -> String {
    let location = remote.map_or_else(String::new, |remote| format!(" on remote {remote}"));
    let skipped = match (skipped, remote) {
        (0, _) => String::new(),
        (skipped, None) => format!(", {skipped} skipped (checked out or in a worktree)"),
        (skipped, Some(_)) => {
            format!(", {skipped} skipped (remote HEAD, unresolved row or no commit)")
        }
    };
    let unmerged = match unmerged {
        0 => String::new(),
        count => format!(", {count} skipped (not known to be merged)"),
    };
    format!("{} in {prefix}{location}{skipped}{unmerged}", plural(count, "branch", "branches"))
}
pub const SIDEBAR_LAYOUT_LOAD_FAILED: &str = "Could not restore the sidebar section layout";
pub const SIDEBAR_LAYOUT_SAVE_FAILED: &str = "Could not save the sidebar section layout";
pub const MENU_REASON_LAST_SECTION: &str = "At least one section stays visible";
pub const MENU_CHECK_MARK: &str = "\u{2713}";

pub const MENU_PUSH_TAG: &str = "Push tag";
pub const CONFIRM_WARNING_PUSH_TAG: &str = "The tag is published on the remote for everyone.";
pub const SIGN_TAG: &str = "Sign";
pub const TAG_SIGNED_BY_CONFIG: &str = "tag.gpgSign is on: this tag is signed.";
pub const TAG_SIGNING_NEEDS_MESSAGE: &str =
    "tag.gpgSign is on: a signed tag needs a message, use the annotated tag.";
pub const JOB_READING_SIGNING: &str = "Reading signing settings";

pub fn menu_push_tag(remote: &str) -> String {
    format!("Push tag to {remote}")
}

pub fn push_tag_subject(tag: &str, remote: &str) -> String {
    format!("{tag} to {remote}")
}

pub fn tag_pushed(tag: &str) -> String {
    format!("Pushed tag {tag}")
}
