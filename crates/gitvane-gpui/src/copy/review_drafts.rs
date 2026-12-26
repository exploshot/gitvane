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
pub const REVIEW_PENDING_EDIT: &str = "Edit";
pub const REVIEW_PENDING_DELETE: &str = "Remove";
pub const REVIEW_PENDING_EDIT_SAVE: &str = "Save";
pub const REVIEW_PENDING_EDIT_PLACEHOLDER: &str = "Edit the pending comment";
pub const REVIEW_PENDING_STALE: &str = "Stale";
pub const REVIEW_PENDING_ON_FILE: &str = "Goes on the file";
pub const REVIEW_PENDING_SEND_ON_FILE: &str = "Send on the file";
pub const REVIEW_PENDING_NOT_ON_FILE: &str = "Do not send on the file";
pub const REVIEW_DRAFT_PLACE_FAILED: &str =
    "Could not place the pending comments on the new commits";
pub const REVIEW_DRAFT_EDIT_DROPPED: &str = "A pending comment was removed while you edited it";
pub const REVIEW_DRAFT_EDIT_GONE: &str = "Your unsaved text";
pub const REVIEW_DRAFT_KEPT: &str =
    "Saved as a draft comment. It is not sent until you submit your review.";
pub const REVIEW_UNSENT_TITLE: &str = "Discard the unfinished text?";
pub const REVIEW_UNSENT_SUMMARY: &str = "Review summary";
pub const REVIEW_UNSENT_QUICK_REVIEW: &str = "Quick review text";
pub const REVIEW_UNSENT_PR_COMMENT: &str = "Pull request comment";
pub const REVIEW_UNSENT_COMMENT: &str = "Draft comment";
pub const REVIEW_UNSENT_WARNING: &str = "This text is not saved. It is lost if you close.";
pub const REVIEW_UNSENT_DISCARD: &str = "Discard and close";
pub const REVIEW_UNSENT_KEEP: &str = "Keep editing";
pub const REVIEW_DRAFT_COMMIT_MISSING: &str = "A commit of this review is no longer available, most likely after a force-push. Reload the review and try again";
pub const REVIEW_DRAFTS_CHANGED_UNSENT: &str =
    "The review was not sent because its draft comments changed.";
pub const REVIEW_DRAFTS_COUNT_FAILED: &str = "The draft comments could not be counted";
pub const REVIEW_DRAFT_INSERT_SUGGESTION: &str = "Insert suggestion";
pub const REVIEW_DRAFT_SUGGESTION_UNAVAILABLE: &str =
    "The selected lines are not fully visible in the diff";
pub const REVIEW_DRAFT_SAVE: &str = "Save comment";
pub const REVIEW_DRAFT_SAVING: &str = "Saving\u{2026}";
pub const REVIEW_DRAFT_PLACEHOLDER: &str = "Write the comment";
pub const REVIEW_DRAFT_BODY_REQUIRED: &str = "Write a comment before saving";
pub use gitvane_core::review_drafts::{
    REVIEW_DRAFT_APPROVAL_ON_FILE, REVIEW_DRAFT_BASE_UNFETCHED, REVIEW_DRAFT_COMMIT_GONE,
    REVIEW_DRAFT_HEAD_MOVED, REVIEW_DRAFT_LINE_INVALID, REVIEW_DRAFT_LOCKED,
    REVIEW_DRAFT_STALE_UNDECIDED,
};
pub fn review_pending_count(count: usize) -> String {
    super::plural(count, "pending comment", "pending comments")
}
pub fn review_drafts_go_along(count: usize) -> String {
    match count {
        1 => "1 draft comment goes along".to_owned(),
        _ => format!("{count} draft comments go along"),
    }
}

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

pub fn review_draft_composer_title(location: &str) -> String {
    format!("Comment on {location}")
}
pub const REVIEW_DRAFT_RECONCILED: &str = "Checked the submission with the provider";
pub const REVIEW_DRAFT_RECOVERY_FAILED: &str = "Could not update the pending review comments";
pub const REVIEW_DRAFT_NOTHING_TO_SAVE: &str = "There is no pending comment to save";
pub const REVIEW_DRAFT_COMMENT_MISSING: &str = "The pending comment no longer exists";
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

pub const REVIEW_UNSENT_COMMIT_MESSAGE: &str = "Commit message";
pub const REVIEW_UNSENT_ISSUE_COMMENT: &str = "Issue comment";
pub const REVIEW_UNSENT_AGENT_TASK: &str = "Agent task";
pub const REVIEW_UNSENT_FLOW_TEXT: &str = "Flow text";
pub const REVIEW_UNSENT_PULL_REQUEST_TEXT: &str = "Pull request title and description";
pub const REVIEW_UNSENT_NEW_PULL_REQUEST: &str = "New pull request";
pub const REVIEW_UNSENT_CREATING_PULL_REQUEST: &str = "A pull request that is being created";
pub const REVIEW_UNSENT_MESSAGE_REWRITE: &str = "Commit message rewrite";
pub const REVIEW_UNSENT_PATCH: &str = "Pasted patch";
pub const CONFLICT_CHOICES_LOST: &str = "Conflict choices were not kept";

const LOST_CHOICES_NAMED: usize = 3;

pub fn conflict_choices_lost(paths: &[String]) -> String {
    let named = paths.len().min(LOST_CHOICES_NAMED);
    let mut names = paths[..named].join(", ");
    if paths.len() > named {
        names = format!("{names} and {} more", paths.len() - named);
    }
    let them = if paths.len() == 1 { "it" } else { "them" };
    format!("{names} changed on disk. Open {them} in the conflict view and choose again.")
}
