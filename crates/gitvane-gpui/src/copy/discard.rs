use shared_types::{
    DiscardConflict, DiscardNotSavedReason, DiscardOperation, DiscardRestoreOutcome,
    DiscardRestoreStatus,
};

use super::managed::scaled_bytes;
use super::plural;

pub const ACTION_RESTORE: &str = "Restore";
pub const JOB_RESTORING_DISCARD: &str = "Restoring discarded changes";
pub const JOB_DELETING_DISCARD: &str = "Deleting discard entry";
pub const RESTORE_DISCARD_FAILED: &str = "Could not restore the discarded changes";

pub const FILE_REVERTED_MESSAGE: &str = "File reverted";
pub const DISCARD_CLEANUP_WARNING: &str = "Old discards were not fully cleaned up";
pub const DISCARD_HUNK_MESSAGE: &str = "Hunk discarded";
pub const DISCARD_RESET_HARD_MESSAGE: &str = "Changes discarded";
pub const DISCARD_UNKNOWN_OPERATION_MESSAGE: &str = "Changes discarded (unrecognised operation)";
pub const DISCARD_UNSAVED_PATHS: &str = "These paths were not saved and cannot be brought back";

pub fn discard_files_message(count: usize) -> String {
    format!("Changes to {} discarded", plural(count, "file", "files"))
}

pub fn discard_lines_message(count: usize) -> String {
    format!("{} discarded", plural(count, "line", "lines"))
}

pub fn discard_evicted_detail(count: usize) -> String {
    let entries = plural(count, "older entry was", "older entries were");
    format!("{entries} deleted for good to make room.")
}

pub fn discard_not_saved_detail(reason: DiscardNotSavedReason) -> &'static str {
    match reason {
        DiscardNotSavedReason::TooManyPaths => {
            "Too many paths changed at once; nothing was saved for this change."
        }
        DiscardNotSavedReason::TooLarge => {
            "The change was too large to save; nothing was saved for this change."
        }
        DiscardNotSavedReason::Failed => "Saving this change failed; nothing was saved.",
    }
}

pub const DISCARD_SAVE_REQUIRED_TITLE: &str = "Some changes cannot be saved";
pub const DISCARD_SAVE_REQUIRED_WARNING: &str = "Continuing discards these paths without a way to bring them back. Saved changes can be brought back in a checkout at the same commit. Ignored files are not saved.";
pub const DISCARD_WITHOUT_BACKUP: &str = "Discard without backup";
pub const ABORT_CHANGES_TITLE: &str = "Abort and discard your changes?";
pub const ABORT_CHANGES_WARNING: &str = "These files hold changes made by hand. They are kept with the discarded changes for 14 days and can be restored there.";
pub const ABORT_CHANGES_SUBJECT: &str = "Changed by hand";
pub const ABORT_CHANGES_CONFIRM: &str = "Abort and keep them";
pub const DISCARD_PROMPT_STALE: &str =
    "That checkout is no longer shown; nothing was discarded. Try again from here.";

pub const DISCARDS_OPEN: &str = "Discarded changes";
pub const DISCARDS_MODAL_TITLE: &str = "Discarded changes";
pub const DISCARDS_LOADING: &str = "Reading discarded changes";
pub const DISCARDS_LOAD_FAILED: &str = "Could not read discarded changes";
pub const DISCARDS_EMPTY: &str = "No discarded changes in the last 14 days";
pub const DISCARDS_CLOSE: &str = "Close";
pub const DISCARDS_COLUMN_FILES: &str = "Files";
pub const DISCARDS_COLUMN_SIZE: &str = "Size";
pub const DISCARDS_COLUMN_TIME: &str = "Time";
pub const DISCARDS_NO_PATHS: &str = "(no paths)";
pub const DISCARDS_DELETE: &str = "Delete for good";
pub const DISCARDS_DELETE_TITLE: &str = "Delete this discard entry for good?";
pub const DISCARDS_DELETE_WARNING: &str =
    "This discard entry is deleted permanently and cannot be brought back.";
pub const DISCARDS_DELETE_FAILED: &str = "Could not delete the discard entry";
pub const DISCARDS_KEY_HINT: &str = "Esc closes";

pub fn discard_operation_label(operation: DiscardOperation) -> &'static str {
    match operation {
        DiscardOperation::Paths => "Files",
        DiscardOperation::Hunk => "Hunk",
        DiscardOperation::ResetHard => "Hard reset",
        DiscardOperation::Merge => "Merge",
        DiscardOperation::Rebase => "Rebase",
    }
}

pub fn discard_row_size(bytes: u64) -> String {
    scaled_bytes(u128::from(bytes))
}

pub fn discard_row_files(paths: &[String]) -> String {
    match paths.split_first() {
        Some((first, [])) => first.clone(),
        Some((first, rest)) => format!("{first} + {} more", rest.len()),
        None => DISCARDS_NO_PATHS.to_owned(),
    }
}

pub fn discards_budget_line(used_bytes: u64, max_bytes: u64, retention_days: u32) -> String {
    format!(
        "{} of {} used \u{b7} kept {retention_days} days",
        scaled_bytes(u128::from(used_bytes)),
        scaled_bytes(u128::from(max_bytes)),
    )
}

pub fn discards_unreadable_note(count: usize) -> String {
    format!("{} could not be read and were skipped", plural(count, "entry", "entries"))
}

pub fn discard_restore_summary(outcome: &DiscardRestoreOutcome) -> String {
    match outcome.status {
        DiscardRestoreStatus::Applied => {
            format!("Restored {}", plural(outcome.restored_paths.len(), "file", "files"))
        }
        DiscardRestoreStatus::Conflicted => format!(
            "Restored {}, {} left with a conflict",
            plural(outcome.restored_paths.len(), "file", "files"),
            outcome.conflicted_paths.len()
        ),
    }
}

pub fn discard_conflict_line(conflict: &DiscardConflict) -> String {
    format!("{}: {}", conflict.path, conflict.reason)
}

pub const DISCARD_FILE_WARNING: &str = "Working-tree changes to this file are discarded. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first. Ignored files are not saved.";
pub const DISCARD_FILES_WARNING: &str = "Working-tree changes to these files are discarded. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first. Ignored files are not saved.";
pub const DISCARD_RESET_WARNING: &str = "The current branch moves to this commit and uncommitted changes are discarded. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first. Ignored files are not saved.";
pub const DISCARD_WORKTREE_WARNING: &str = "Local changes are saved before the directory is removed and can be brought back in a checkout at the same commit. Ignored files are not saved.";

pub const DISCARD_WORKTREE_BRANCH_WARNING: &str = "The worktree directory and its branch are deleted. Local changes are saved first and can be brought back in a checkout at the same commit. Ignored files are not saved.";
pub const DISCARD_BRANCH_WARNING: &str = "The branch and its worktree are removed. Undo restores the branch, not the worktree directory. Local changes are saved first and can be brought back in a checkout at the same commit. Ignored files are not saved.";
