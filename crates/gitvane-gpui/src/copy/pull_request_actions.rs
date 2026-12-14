pub const PR_ACTION_MERGE: &str = "Merge";
pub const PR_ACTION_CLOSE: &str = "Close";
pub const PR_ACTION_REOPEN: &str = "Reopen";
pub const PR_ACTION_MARK_READY: &str = "Mark ready";
pub const PR_ACTION_CHECKOUT: &str = "Check out";
pub const PR_ACTION_RERUN_CHECKS: &str = "Re-run failed checks";
pub const PR_ACTION_ADD_REVIEWER: &str = "Add reviewer";
pub const PR_ACTION_REMOVE_REVIEWER: &str = "Remove reviewer";
pub const PR_REVIEWER_PLACEHOLDER: &str = "Reviewer login";
pub const PR_REVIEWER_EMPTY: &str = "Enter a reviewer login first";
pub const PR_ACTION_BUTTON_SQUASH: &str = "Squash and merge";
pub const PR_ACTION_BUTTON_REBASE: &str = "Rebase and merge";
pub const PR_ACTION_MERGE_METHODS: &str = "Merge method";
pub const PR_ACTION_METHOD_MERGE: &str = "Merge commit";
pub const PR_ACTION_METHOD_SQUASH: &str = "Squash and merge";
pub const PR_ACTION_METHOD_REBASE: &str = "Rebase and merge";
pub const PR_ACTION_BUSY: &str = "Another pull request action is running";
pub const PR_ACTION_ACCOUNT_UNAVAILABLE: &str = "The account for this pull request is unavailable";
pub const PR_ACTION_NO_HEAD: &str = "The head commit of this pull request is not known yet";
pub const PR_ACTION_NOT_OPEN: &str = "The pull request is not open";
pub const PR_ACTION_NOT_CLOSED: &str = "The pull request is not closed";
pub const PR_ACTION_NOT_DRAFT: &str = "The pull request is not a draft";
pub const PR_ACTION_DRAFT: &str = "Mark the draft ready before merging";
pub const PR_ACTION_CHECKS_FAILING: &str = "Checks are failing";
pub const PR_ACTION_CHECKS_UNKNOWN: &str = "Checks are not fully loaded yet";
pub const PR_ACTION_NO_FAILED_CHECKS: &str = "No checks have failed";
pub const PR_ACTION_NO_LOCAL_REPOSITORY: &str = "Open this repository locally to check it out";
pub const PR_CONFIRM_MERGE_TITLE: &str = "Merge pull request";
pub const PR_CONFIRM_MERGE_WARNING: &str =
    "The provider merges the pull request into its base branch.";
pub const PR_CONFIRM_CLOSE_TITLE: &str = "Close pull request";
pub const PR_CONFIRM_CLOSE_WARNING: &str = "The pull request is closed without merging.";
pub const JOB_PR_MERGE: &str = "Merging pull request";
pub const JOB_PR_CLOSE: &str = "Closing pull request";
pub const JOB_PR_REOPEN: &str = "Reopening pull request";
pub const JOB_PR_MARK_READY: &str = "Marking pull request ready";
pub const JOB_PR_RERUN_CHECKS: &str = "Re-running failed checks";
pub const JOB_PR_RERUN_JOB: &str = "Re-running check job";
pub const JOB_PR_REVIEWERS: &str = "Requesting pull request reviewers";
pub const JOB_PR_REVIEWERS_REMOVE: &str = "Removing pull request reviewers";
pub const JOB_PR_LABELS: &str = "Updating pull request labels";
pub const JOB_PR_CHECKOUT: &str = "Checking out pull request";
pub const PR_MERGE_FAILED: &str = "Could not merge the pull request";
pub const PR_CLOSE_FAILED: &str = "Could not close the pull request";
pub const PR_REOPEN_FAILED: &str = "Could not reopen the pull request";
pub const PR_MARK_READY_FAILED: &str = "Could not mark the pull request ready";
pub const PR_RERUN_CHECKS_FAILED: &str = "Could not re-run the failed checks";
pub const PR_RERUN_JOB_FAILED: &str = "Could not re-run the check job";
pub const PR_REVIEWERS_FAILED: &str = "Could not request reviewers";
pub const PR_REVIEWERS_REMOVE_FAILED: &str = "Could not remove reviewers";
pub const PR_LABELS_FAILED: &str = "Could not update the labels";
pub const PR_CHECKOUT_FAILED: &str = "Could not check out the pull request";
pub const PR_ACTION_UNCONFIRMED: &str = "The provider did not confirm the pull request action";
pub const PR_CHECKOUT_DIRTY: &str =
    "Pull request checkout refused: the working tree has local changes";
pub const PR_CHECKOUT_NO_REMOTE: &str =
    "This repository has no remote to fetch the pull request from";
pub const PROVIDER_ACCOUNT_NOT_CONNECTED: &str =
    "The provider account for this pull request is not connected";
pub const PR_ACTION_NO_REPOSITORY: &str = "No local repository is open for this pull request";

pub fn pr_action_subject(reference: &str, title: &str) -> String {
    format!("{reference} {title}")
}

pub const PR_ACTION_FAILED_TO_START: &str = "Pull request action could not start";
