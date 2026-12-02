use super::diff_thread_range;

pub const JOB_LOADING_REVIEW_DRAFTS: &str = "Loading pending review comments";
pub const JOB_SAVING_REVIEW_DRAFT: &str = "Saving pending review comment";
pub const JOB_RECOVERING_REVIEW_DRAFT: &str = "Updating pending review comments";
pub const JOB_DELETING_REVIEW_DRAFT: &str = "Deleting pending review comment";
pub const REVIEW_DRAFTS_LOAD_FAILED: &str = "Could not load the pending review comments";
pub const REVIEW_DRAFT_SAVE_FAILED: &str = "Could not save the pending review comment";
pub const REVIEW_DRAFT_MARKS_FAILED: &str = "Could not mark the pending comment ranges";
pub const REVIEW_DRAFT_DELETE_FAILED: &str = "Could not delete the pending review comment";
pub const REVIEW_SIDE_TAB_PENDING: &str = "Pending";
pub const REVIEW_PENDING_EMPTY: &str = "No pending comments. Click a diff line to add one";
pub const REVIEW_PENDING_UNLINKED: &str =
    "Link this repository to a local checkout to keep pending comments";
pub const REVIEW_PENDING_FAILED: &str = "The pending comments could not be loaded";
pub const REVIEW_PENDING_EDIT: &str = "Edit";
pub const REVIEW_PENDING_DELETE: &str = "Remove";
pub const REVIEW_PENDING_EDIT_SAVE: &str = "Save";
pub const REVIEW_PENDING_EDIT_CANCEL: &str = "Cancel";
pub const REVIEW_PENDING_EDIT_PLACEHOLDER: &str = "Edit the pending comment";
pub const REVIEW_SUBMIT_REVIEW: &str = "Submit review";
pub const REVIEW_PENDING_STALE: &str = "Stale";
pub const REVIEW_DRAFT_CANCEL: &str = "Cancel";
pub const REVIEW_DRAFT_DISCARDED: &str = "The unsaved comment text was discarded";
pub const REVIEW_DRAFT_SAVE: &str = "Save comment";
pub const REVIEW_DRAFT_SAVING: &str = "Saving\u{2026}";
pub const REVIEW_DRAFT_PLACEHOLDER: &str = "Write the comment";
pub const REVIEW_DRAFT_BODY_REQUIRED: &str = "Write a comment before saving";
pub const REVIEW_DRAFT_HEAD_MOVED: &str =
    "The pull request head moved since the pending comments were written";
pub const REVIEW_DRAFT_BASE_MISSING: &str = "The provider did not report the base commit";
pub const REVIEW_DRAFT_LINE_INVALID: &str = "The commented line number is out of range";
pub const REVIEW_DRAFT_NOT_FOUND: &str = "The pending comment no longer exists";
pub fn review_pending_count(count: usize) -> String {
    match count {
        1 => "1 pending comment".to_owned(),
        _ => format!("{count} pending comments"),
    }
}
pub const REVIEW_DRAFT_COMPOSER_NEW: &str = "Add a pending comment";

pub fn review_pending_location<T: std::fmt::Display + PartialOrd>(
    path: &str,
    first: T,
    last: T,
) -> String {
    if first < last {
        format!("{path} {}", diff_thread_range(first, last))
    } else {
        format!("{path}:{last}")
    }
}

pub fn review_draft_composer_title(heading: &str, location: &str) -> String {
    format!("{heading}: {location}")
}
pub const REVIEW_DRAFT_RECONCILED: &str = "Checked the submission with the provider";
pub const REVIEW_DRAFT_RECOVERY_FAILED: &str = "Could not update the pending review comments";
pub const REVIEW_DRAFT_LOCKED: &str =
    "The pending comments are locked by an earlier submission. Resolve them in the Pending tab";
pub const REVIEW_DRAFT_BUSY: &str = "Wait for the pending comment update to finish";
pub const REVIEW_DRAFT_COMPOSER_OPEN: &str =
    "Save or close the pending comment before updating the pending comments";
pub const REVIEW_DRAFT_NOT_READY: &str =
    "The pending comments are not loaded. Refresh the review and try again";
pub const REVIEW_PENDING_UNCONFIRMED: &str =
    "A previous submission was not confirmed. Check it with the provider, or resolve it here";
pub const REVIEW_PENDING_INTERRUPTED: &str = "A previous submission was interrupted. Check it with the provider before discarding these comments";
pub const REVIEW_PENDING_HEAD_MOVED: &str =
    "The pull request head moved. Discard these comments to review the new head";
pub const REVIEW_PENDING_RECONCILE: &str = "Check with provider";
pub const REVIEW_PENDING_CONFIRM: &str = "Mark as submitted";
pub const REVIEW_PENDING_REOPEN: &str = "Reopen for editing";
pub const REVIEW_PENDING_DISCARD: &str = "Discard pending comments";
pub const REVIEW_PENDING_DISCARD_CONFIRM: &str = "Confirm discard";
