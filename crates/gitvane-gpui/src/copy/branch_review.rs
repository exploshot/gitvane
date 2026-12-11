pub const BRANCH_REVIEW_TITLE: &str = "Branch review";
pub const BRANCH_REVIEW_CLOSE: &str = "Close";
pub const BRANCH_REVIEW_BRANCH: &str = "Branch";
pub const BRANCH_REVIEW_BRANCH_PLACEHOLDER: &str = "Branch name";
pub const BRANCH_REVIEW_PATH: &str = "File path";
pub const BRANCH_REVIEW_PATH_PLACEHOLDER: &str = "File path for a new thread";
pub const BRANCH_REVIEW_LINE: &str = "Line";
pub const BRANCH_REVIEW_LINE_PLACEHOLDER: &str = "Line number for a new thread";
pub const BRANCH_REVIEW_BODY: &str = "Comment";
pub const BRANCH_REVIEW_BODY_PLACEHOLDER: &str = "Comment text";
pub const BRANCH_REVIEW_LOAD: &str = "Show review";
pub const BRANCH_REVIEW_OPEN_THREAD: &str = "Open thread";
pub const BRANCH_REVIEW_REPLY: &str = "Reply to selected thread";
pub const BRANCH_REVIEW_RESOLVE: &str = "Resolve";
pub const BRANCH_REVIEW_REOPEN: &str = "Reopen";
pub const BRANCH_REVIEW_RESOLVED: &str = "resolved";
pub const BRANCH_REVIEW_VERDICTS: &str = "Verdicts";
pub const BRANCH_REVIEW_THREADS: &str = "Threads";
pub const BRANCH_REVIEW_APPROVE: &str = "Approve";
pub const BRANCH_REVIEW_COMMENT: &str = "Comment only";
pub const BRANCH_REVIEW_REQUEST_CHANGES: &str = "Request changes";
pub const BRANCH_REVIEW_NO_THREADS: &str = "This branch has no review threads at this head.";
pub const BRANCH_REVIEW_NO_VERDICTS: &str = "No verdicts at this head.";
pub const BRANCH_REVIEW_REANCHORED: &str = "re-anchored to this head";
pub const BRANCH_REVIEW_OUTDATED: &str = "outdated";
pub const BRANCH_REVIEW_STALE: &str = "on unavailable heads hidden";
pub const BRANCH_REVIEW_BRANCH_REQUIRED: &str = "Enter a branch name to review.";
pub const BRANCH_REVIEW_BODY_REQUIRED: &str = "Enter a comment first.";
pub const BRANCH_REVIEW_THREAD_REQUIRED: &str = "Select a thread to reply to.";
pub const BRANCH_REVIEW_LINE_INVALID: &str = "Enter a line number for the new thread.";
pub const BRANCH_REVIEW_FAILED: &str = "Could not load the branch review";
pub const JOB_BRANCH_REVIEW: &str = "Loading branch review";

pub fn branch_review_count_line(count: usize, what: &str) -> String {
    format!("{count} thread(s) {what}")
}

pub fn branch_review_head_line(branch: &str, head: &str) -> String {
    format!("{branch} at {head}")
}

pub fn branch_review_verdict_line(reviewer: &str, verdict: &str) -> String {
    format!("{reviewer}: {verdict}")
}
