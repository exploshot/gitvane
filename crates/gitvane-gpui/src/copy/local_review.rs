use shared_errors::LocalAgentReviewAvailability;

pub const LOCAL_REVIEW_PROJECTION_FAILED: &str =
    "The change was saved but the review index could not be updated";
pub const LOCAL_REVIEW_HEAD_LABEL: &str = "Head branch";
pub const LOCAL_REVIEW_HEAD_PLACEHOLDER: &str = "Branch to advance the head to";
pub const LOCAL_REVIEW_TARGET_LABEL: &str = "Target branch";
pub const LOCAL_REVIEW_TARGET_PLACEHOLDER: &str = "Branch to merge into";
pub const LOCAL_REVIEW_REPLY_LABEL: &str = "Reply";
pub const LOCAL_REVIEW_REPLY_PLACEHOLDER: &str = "Reply to the selected thread";
pub const LOCAL_REVIEW_ADVANCE: &str = "Advance head";
pub const LOCAL_REVIEW_RUN_CHECKS: &str = "Run checks";
pub const LOCAL_REVIEW_MERGE: &str = "Merge";
pub const LOCAL_REVIEW_SQUASH: &str = "Squash";
pub const LOCAL_REVIEW_SEND_REPLY: &str = "Send reply";
pub const LOCAL_REVIEW_RESOLVE: &str = "Resolve";
pub const LOCAL_REVIEW_RESOLVED_TAG: &str = "Resolved";
pub const LOCAL_REVIEW_THREADS_TITLE: &str = "Threads";
pub const LOCAL_REVIEW_THREADS_EMPTY: &str = "No review threads.";
pub const LOCAL_REVIEW_AUTHOR_YOU: &str = "You";
pub const LOCAL_REVIEW_AUTHOR_UNVERIFIED: &str = "Unknown author";
pub const LOCAL_REVIEW_UNVERIFIED_HEADING: &str = "May be from an agent, not sent unless chosen";
pub const LOCAL_REVIEW_UNVERIFIED_INCLUDE: &str = "Include";
pub const LOCAL_REVIEW_LINE_SEPARATOR: &str = ":";
pub const LOCAL_REVIEW_OUTDATED_SEPARATOR: &str = " ";
pub const LOCAL_REVIEW_CHECK_NONE: &str = "No check run for this head.";
pub const LOCAL_REVIEW_CHECK_NOT_RUN: &str = "Checks have not run.";
pub const LOCAL_REVIEW_CHECK_GREEN: &str = "Checks green.";
pub const LOCAL_REVIEW_CHECK_RED_PREFIX: &str = "Checks red: ";
pub const LOCAL_REVIEW_MERGE_TITLE: &str = "Merge local pull request";
pub const LOCAL_REVIEW_MERGE_WARNING: &str = "The target branch moves to the merge result.";
pub const LOCAL_REVIEW_SQUASH_TITLE: &str = "Squash local pull request";
pub const LOCAL_REVIEW_SQUASH_WARNING: &str =
    "The target branch receives one squashed commit of this pull request.";
pub const LOCAL_REVIEW_TARGET_REQUIRED: &str = "Enter the target branch first.";
pub const LOCAL_REVIEW_HEAD_REQUIRED: &str = "Enter the head branch first.";
pub const LOCAL_REVIEW_REPLY_REQUIRED: &str = "Select a thread and enter a reply first.";
pub const LOCAL_REVIEW_THREAD_REQUIRED: &str = "Select a thread first.";
pub const LOCAL_REVIEW_MISSING: &str = LocalAgentReviewAvailability::PullRequestUnavailable.text();
pub const LOCAL_REVIEW_UNREADABLE_NAMESPACE_LIMIT: &str =
    "The repository holds too many local pull requests to read this one.";
pub const LOCAL_REVIEW_UNREADABLE_REFERENCE: &str =
    "The local pull request reference is malformed or missing.";
pub const LOCAL_REVIEW_UNREADABLE_OBJECT: &str =
    "The local pull request's stored data is missing or invalid.";
pub const LOCAL_REVIEW_UNREADABLE_MANIFEST: &str =
    "The local pull request record is invalid or from an unsupported version.";
pub const LOCAL_REVIEW_UNREADABLE_REVISION: &str =
    "The local pull request revision history is broken.";
pub const LOCAL_REVIEW_UNREADABLE_COMPARISON: &str =
    "The commit this pull request compares against is missing.";
pub const LOCAL_REVIEW_LOAD_FAILED: &str = "The local review could not be loaded";
pub const LOCAL_REVIEW_ADVANCE_FAILED: &str = "The pull request head could not be advanced";
pub const LOCAL_REVIEW_CHECKS_FAILED: &str = "The checks could not be run";
pub const LOCAL_REVIEW_MERGE_FAILED: &str = "The pull request could not be merged";
pub const LOCAL_REVIEW_REPLY_FAILED: &str = "The reply could not be sent";
pub const LOCAL_REVIEW_RESOLVE_FAILED: &str = "The thread could not be updated";
pub const JOB_LOADING_LOCAL_REVIEW: &str = "Loading local review";
pub const JOB_ADVANCING_LOCAL_REVIEW: &str = "Advancing local pull request head";
pub const JOB_RUNNING_LOCAL_CHECKS: &str = "Running local checks";
pub const JOB_MERGING_LOCAL_REVIEW: &str = "Merging local pull request";
pub const LOCAL_REVIEW_SEND_AGENT: &str = "Send to agent...";
pub const LOCAL_REVIEW_SEND_AGENT_TITLE: &str = "Send your open comments to the agent";
pub const LOCAL_REVIEW_SEND_AGENT_CONFIRM: &str = "Send";
pub const LOCAL_REVIEW_SEND_NO_RUN: &str = "No run of this change can receive comments now";
pub const LOCAL_REVIEW_SEND_TARGET_FAILED: &str = "Could not find the run to send the comments to";

#[must_use]
pub fn local_review_send_recipient(run: &str) -> String {
    format!("Goes to: {run}")
}
pub const JOB_REPLYING_LOCAL_REVIEW: &str = "Sending review reply";
pub const JOB_RESOLVING_LOCAL_REVIEW: &str = "Updating review thread";
pub const LOCAL_REVIEW_CHANGED: &str = LocalAgentReviewAvailability::RevisionChanged.text();
pub const LOCAL_REVIEW_CHANGED_DURING_MERGE: &str =
    "The pull request changed while it was being merged. Try the merge again.";
pub const LOCAL_REVIEW_BUSY: &str = "The repository is busy. Try again shortly.";
pub const LOCAL_REVIEW_CORRUPT: &str = "The local pull request data is corrupt.";
pub const LOCAL_REVIEW_NOT_OPEN: &str = "The local pull request is not open.";
pub const LOCAL_REVIEW_CHECKS_RED: &str = "The checks are red.";
pub const LOCAL_REVIEW_CHECKS_NOT_RUN: &str = "The checks have not run for this head.";
pub const LOCAL_REVIEW_UNRESOLVED_THREADS: &str = "Unresolved review threads remain.";
pub const LOCAL_REVIEW_STATE_UNAVAILABLE: &str =
    LocalAgentReviewAvailability::StorageUnavailable.text();
pub const LOCAL_REVIEW_CONFLICTS: &str = "The merge has conflicts.";
pub const LOCAL_REVIEW_DIRTY_TARGET: &str = "The target worktree has uncommitted changes.";
pub const LOCAL_REVIEW_VM_UNAVAILABLE: &str = "The check VM is unavailable.";
pub const LOCAL_REVIEW_GUEST_UNSUPPORTED: &str = "The check VM does not support this task.";
pub const LOCAL_REVIEW_HEAD_MOVED: &str = "The head moved while the checks ran.";
pub const LOCAL_REVIEW_THREAD_MISSING: &str = "The review thread no longer exists.";
pub const LOCAL_REVIEW_DUPLICATE: &str = "The thread or comment already exists.";
pub const LOCAL_REVIEW_LIMIT: &str = "A review thread or comment limit was reached.";
pub const LOCAL_REVIEW_ANCHOR_OUTSIDE: &str = "The anchor is outside the diff.";
pub const LOCAL_REVIEW_FILES_TITLE: &str = "Files";
pub const LOCAL_REVIEW_FILES_EMPTY: &str = "No changed files.";
pub const LOCAL_REVIEW_FILE_MISSING: &str = "The selected file is no longer in the diff.";
pub const LOCAL_REVIEW_REVISE: &str = "Review with agent";
pub const LOCAL_REVIEW_CANCEL_AGENT: &str = "Cancel agent review";
pub const LOCAL_REVIEW_ACCEPT: &str = "Add as review thread";
pub const LOCAL_REVIEW_REJECT: &str = "Reject";
pub const LOCAL_REVIEW_AGENT_TITLE: &str = "Agent review";
pub const LOCAL_REVIEW_AGENT_HISTORY_TITLE: &str = "Agent review history";
pub const LOCAL_REVIEW_AGENT_HISTORY_SUGGESTIONS_SUFFIX: &str = " suggestions";
pub const LOCAL_REVIEW_AGENT_EMPTY: &str = "No agent review for this revision";
pub const LOCAL_REVIEW_AGENT_NO_SUGGESTIONS: &str = "No pending suggestions";
pub const AGENT_REPORT_SUGGESTIONS: &str = "Suggestions";
pub const AGENT_REPORT_API: &str = "API";
pub const AGENT_REPORT_DEPENDENCIES: &str = "Dependencies";
pub const LOCAL_REVIEW_AGENT_REPOSITORY: &str =
    LocalAgentReviewAvailability::RepositoryUnavailable.text();
pub const LOCAL_REVIEW_AGENT_RUNTIME: &str =
    LocalAgentReviewAvailability::RuntimeUnavailable.text();
pub const LOCAL_REVIEW_AGENT_OUTPUT: &str = LocalAgentReviewAvailability::MalformedOutput.text();
pub const LOCAL_REVIEW_AGENT_SUGGESTION_UNAVAILABLE: &str =
    LocalAgentReviewAvailability::SuggestionUnavailable.text();
pub const LOCAL_REVIEW_REVISE_FAILED: &str = "The agent review could not be run";
pub const LOCAL_REVIEW_SETTLE_FAILED: &str = "The suggestion could not be settled";
pub const JOB_REVISING_LOCAL_REVIEW: &str = "Running agent review";
pub const JOB_SETTLING_LOCAL_REVIEW: &str = "Settling agent suggestion";
pub const LOCAL_REVIEW_TAB_COMMENTS: &str = "Comments";
pub const LOCAL_REVIEW_TAB_AGENT: &str = "Agent";
pub const LOCAL_REVIEW_TAB_CHECKS: &str = "Checks";
pub const LOCAL_REVIEW_STATE_CLOSED: &str = "Closed";
pub const LOCAL_REVIEW_CHECK_PASSED: &str = "Passed";
pub const LOCAL_REVIEW_CHECK_FAILED_EXIT_PREFIX: &str = "Failed, exit ";
pub const LOCAL_REVIEW_CHECK_TEARDOWN_FAILED: &str = "Teardown failed";
pub const LOCAL_REVIEW_CHECK_TIMED_OUT: &str = "Timed out";
pub const LOCAL_REVIEW_CHECK_UNAVAILABLE: &str = "Unavailable";
pub const LOCAL_REVIEW_CHECK_LAUNCH_FAILED: &str = "Launch failed";
