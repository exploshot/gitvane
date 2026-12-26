use std::sync::OnceLock;

use shared_errors::PullRequestStartRejection;
use shared_types::provider::ProviderKind;

use super::{
    REPO_SETTINGS_PROVIDER_FORGEJO, REPO_SETTINGS_PROVIDER_GITHUB, REPO_SETTINGS_PROVIDER_GITLAB,
};

pub const PR_ACTION_MERGE: &str = "Merge";
pub const PR_ACTION_CLOSE: &str = "Close";
pub const PR_ACTION_REOPEN: &str = "Reopen";
pub const PR_ACTION_MARK_READY: &str = "Mark ready";
pub const PR_ACTION_CONVERT_TO_DRAFT: &str = "Convert to draft";
pub const PR_ACTION_CHECKOUT: &str = "Check out";
pub const PR_ACTION_RERUN_CHECKS: &str = "Re-run failed checks";
pub const PR_ACTION_ADD_REVIEWER: &str = "Add reviewer";
pub const PR_ACTION_REMOVE_REVIEWER: &str = "Remove reviewer";
pub const PR_REVIEWER_PLACEHOLDER: &str = "Reviewer login";
pub const PR_ACTION_ADD_LABEL: &str = "Add label";
pub const PR_ACTION_REMOVE_LABEL: &str = "Remove label";
pub const PR_LABEL_PLACEHOLDER: &str = "Label name";
pub const PR_LABEL_EMPTY: &str = "Enter a label name first";
pub const PR_LABEL_SEPARATOR: &str = "A label name cannot contain a comma";
pub const PR_LABEL_TOO_LONG: &str = "A label name can be at most 50 bytes";
pub const PR_LABEL_DUPLICATE: &str = "The pull request already has that label";
pub const PR_LABEL_MISSING: &str = "The pull request no longer has that label";
pub const PR_LABELS_UNKNOWN: &str = "The pull request labels are not loaded yet";
pub const PR_REVIEWER_EMPTY: &str = "Enter a reviewer login first";
pub const PR_REVIEWER_UNKNOWN: &str = "Pick a reviewer from the suggestions";
pub const PR_REVIEWER_SEARCH_FAILED: &str = "Could not search reviewers";
pub const PR_REVIEWER_QUEUE_DROPPED: &str =
    "The reviewer you entered was not added because the search failed";
pub const PR_REVIEWER_READ_ONLY: &str = "You need write access to request reviewers";
pub const PR_ACTION_BUTTON_SQUASH: &str = "Squash and merge";
pub const PR_ACTION_BUTTON_REBASE: &str = "Rebase and merge";
pub const PR_ACTION_MERGE_METHODS: &str = "Merge method";
pub const PR_FAST_FORWARD_MERGE: &str = "Fast-forward merge";
pub const PR_MERGE_WHEN_PIPELINE: &str = "Merge when pipeline succeeds";
pub const PR_SQUASH_WHEN_PIPELINE: &str = "Squash when pipeline succeeds";
pub const PR_CANCEL_AUTO_MERGE: &str = "Cancel auto-merge";
pub const PR_ADD_TO_TRAIN: &str = "Add to merge train";
pub const PR_GITLAB_TRAIN_WARNING: &str =
    "GitLab adds the merge request to the merge train, which merges it after its pipeline passes.";
pub const PR_SKIP_TRAIN: &str = "Merge now, past the train";
pub const PR_SKIP_TRAIN_SQUASH: &str = "Squash and merge now, past the train";
pub const PR_SKIP_TRAIN_WARNING: &str = "GitLab merges at once, without testing this change together with the changes on the merge \
     train. The target branch may break.";
pub const PR_GITLAB_MERGE_WARNING: &str = "GitLab merges the merge request into its target branch.";
pub const PR_GITLAB_AUTO_WARNING: &str =
    "GitLab merges the merge request when the pipeline succeeds. This may happen immediately.";
pub const PR_GITLAB_CANCEL_WARNING: &str =
    "GitLab stops waiting for the pipeline and leaves the merge request open.";
pub const PR_TOKEN_READ_ONLY: &str =
    "This account's token is read-only; connect it again with write access to act here.";
pub const PR_ADMIN_MERGE: &str = "Merge as admin";
pub const PR_ADMIN_MERGE_SQUASH: &str = "Squash and merge as admin";
pub const PR_ADMIN_MERGE_REBASE: &str = "Rebase and merge as admin";
pub const PR_CONFIRM_ADMIN_MERGE_TITLE: &str = "Merge pull request as admin";
pub const PR_CONFIRM_ADMIN_MERGE_WARNING: &str =
    "This bypasses the branch protections that block the merge.";
pub const PR_ACTION_METHOD_MERGE: &str = "Merge commit";
pub const PR_ACTION_METHOD_SQUASH: &str = "Squash and merge";
pub const PR_ACTION_METHOD_REBASE: &str = "Rebase and merge";
pub const PR_ACTION_BUSY: &str = "Another pull request action is running";
pub const PR_ACTION_ACCOUNT_UNAVAILABLE: &str = "The account for this pull request is unavailable";
pub const PR_ACTION_NO_HEAD: &str = "The head commit of this pull request is not known yet";
pub const PR_ACTION_NOT_OPEN: &str = "The pull request is not open";
pub const PR_ACTION_OWN_PULL_REQUEST: &str =
    "You cannot approve or request changes on your own pull request";
pub const PR_ACTION_NOT_CLOSED: &str = "The pull request is not closed";
pub const PR_ACTION_NOT_DRAFT: &str = "The pull request is not a draft";
pub const PR_ACTION_ALREADY_DRAFT: &str = "The pull request is already a draft";
pub const PR_ACTION_DRAFT: &str = "Mark the draft ready before merging";
pub const PR_ACTION_CHECKS_FAILING: &str = "Checks failed or were cancelled";
pub const PR_ACTION_CHECKS_UNKNOWN: &str = "Checks are not fully loaded yet";
pub const PR_CHECKS_PASSED: &str = "Checks passed";
pub const PR_CHECKS_FAILED: &str = "Checks failed";
pub const PR_CHECKS_CANCELLED: &str = "Checks cancelled";
pub const PR_CHECKS_RUNNING: &str = "Checks running";
pub const PR_CHECKS_WAITING: &str = "Checks waiting";
pub const PR_CHECKS_REPORTED_BY_HOST: &str = "Reported by the host";
pub const PR_CHECKS_COUNTS_MISSING: &str = "No counts per check";
pub const PR_CHECKS_MORE: &str = "More";
pub const PR_CI_IN_FORK: &str = "Pipeline in the fork, not counted";
pub const PR_ACTION_CHECKS_FORK: &str = "The pipeline ran in the fork and is not counted";
pub const PR_ACTION_NO_FAILED_CHECKS: &str = "No checks failed or were cancelled";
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
pub const JOB_PR_CONVERT_TO_DRAFT: &str = "Converting pull request to draft";
pub const JOB_PR_RERUN_CHECKS: &str = "Re-running failed checks";
pub const JOB_PR_RERUN_JOB: &str = "Re-running check job";
pub const JOB_PR_REVIEWERS: &str = "Requesting pull request reviewers";
pub const JOB_PR_REVIEWERS_REMOVE: &str = "Removing pull request reviewers";
pub const JOB_PR_LABELS: &str = "Updating pull request labels";
pub const JOB_PR_TEXT: &str = "Updating pull request title and text";
pub const JOB_PR_COMMENT: &str = "Posting pull request comment";
pub const JOB_PR_CHECKOUT: &str = "Checking out pull request";
pub const PR_MERGE_FAILED: &str = "Could not merge the pull request";
pub const PR_CLOSE_FAILED: &str = "Could not close the pull request";
pub const PR_REOPEN_FAILED: &str = "Could not reopen the pull request";
pub const PR_MARK_READY_FAILED: &str = "Could not mark the pull request ready";
pub const PR_CONVERT_TO_DRAFT_FAILED: &str = "Could not convert the pull request to draft";
pub const PR_RERUN_CHECKS_FAILED: &str = "Could not re-run the failed checks";
pub const PR_RERUN_JOB_FAILED: &str = "Could not re-run the check job";
pub const PR_REVIEWERS_FAILED: &str = "Could not request reviewers";
pub const PR_REVIEWERS_REMOVE_FAILED: &str = "Could not remove reviewers";
pub const PR_LABELS_FAILED: &str = "Could not update the labels";
pub const PR_TEXT_FAILED: &str = "Could not update the title and text";
pub const PR_COMMENT_FAILED: &str = "Could not post the comment";
pub const PR_COMMENT_EMPTY: &str = "Write a comment first";
pub const PR_COMMENT_PLACEHOLDER: &str = "Leave a comment";
pub const PR_COMMENT_POST: &str = "Comment";
pub const PR_CHECKOUT_FAILED: &str = "Could not check out the pull request";
pub const PR_ACTION_UNCONFIRMED: &str = "The provider did not confirm the pull request action";
pub const PROVIDER_ACCOUNT_NOT_CONNECTED: &str =
    "The provider account for this pull request is not connected";
pub const PR_ACTION_NO_REPOSITORY: &str = "No local repository is open for this pull request";

pub fn pr_action_subject(reference: &str, title: &str) -> String {
    format!("{reference} {title}")
}

pub const PR_ACTION_FAILED_TO_START: &str = "Pull request action could not start";

const PR_MERGE_OPTIONS_FAILED: &str = "Could not load merge options";
pub const PR_MERGE_CHECKING: &str = "Checking merge options…";
const PR_MERGE_UNAVAILABLE: &str =
    "Could not verify merge options. Refresh or open the pull request in the browser.";
const PR_MERGE_BLOCKED: &str = "No merge action is available for this pull request";

pub fn provider_label(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::GitHub => REPO_SETTINGS_PROVIDER_GITHUB,
        ProviderKind::GitLab => REPO_SETTINGS_PROVIDER_GITLAB,
        ProviderKind::Forgejo => REPO_SETTINGS_PROVIDER_FORGEJO,
    }
}

type ProviderTexts = [OnceLock<String>; 3];

fn provider_text(
    texts: &'static ProviderTexts,
    kind: ProviderKind,
    text: fn(&str) -> String,
) -> &'static str {
    let [github, gitlab, forgejo] = texts;
    let slot = match kind {
        ProviderKind::GitHub => github,
        ProviderKind::GitLab => gitlab,
        ProviderKind::Forgejo => forgejo,
    };
    slot.get_or_init(|| text(provider_label(kind)))
}

pub fn pr_merge_options_failed(kind: Option<ProviderKind>) -> &'static str {
    static TEXTS: ProviderTexts = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    match kind {
        Some(kind) => provider_text(&TEXTS, kind, |provider| {
            format!("Could not load {provider} merge options")
        }),
        None => PR_MERGE_OPTIONS_FAILED,
    }
}

pub fn pr_merge_unavailable(kind: Option<ProviderKind>) -> &'static str {
    static TEXTS: ProviderTexts = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    match kind {
        Some(kind) => provider_text(&TEXTS, kind, |provider| {
            format!(
                "Could not verify merge options. Refresh or open the pull request on {provider}."
            )
        }),
        None => PR_MERGE_UNAVAILABLE,
    }
}

pub fn pr_merge_blocked(kind: Option<ProviderKind>) -> &'static str {
    static TEXTS: ProviderTexts = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    match kind {
        Some(kind) => provider_text(&TEXTS, kind, |provider| {
            format!("{provider} has no available merge action for this pull request")
        }),
        None => PR_MERGE_BLOCKED,
    }
}

pub const PR_START_NOT_LINKED: &str = "This repository has no remote linked to a connected GitHub, GitLab or Forgejo account, cloud or self-hosted";

pub fn pr_start_refusal(reason: PullRequestStartRejection) -> String {
    match reason {
        PullRequestStartRejection::DisconnectedAccount => "Connect a GitHub, GitLab or Codeberg (Forgejo) account in Settings. Pull requests cannot be started from here on self-hosted servers yet".to_owned(),
        PullRequestStartRejection::RemoteNotLinked => "The selected remote is not linked to a repository of a connected GitHub, GitLab or Forgejo account, cloud or self-hosted".to_owned(),
        PullRequestStartRejection::UnsupportedHost => "Starting a pull request works on github.com, gitlab.com and codeberg.org. On self-hosted GitHub, GitLab or Forgejo servers, start it on the server's website".to_owned(),
        PullRequestStartRejection::RemoteAmbiguous
        | PullRequestStartRejection::MissingDefaultBranch
        | PullRequestStartRejection::DefaultBranch
        | PullRequestStartRejection::StaleRemoteBranch => reason.to_string(),
    }
}
pub const PR_AUTO_QUEUE: &str = "Enable auto-merge via queue";
pub const PR_AUTO_QUEUE_WARNING: &str = "GitHub will add this pull request to the merge queue when it meets the requirements. The queue chooses the merge method.";
pub const PR_AUTO_MERGE: &str = "Enable auto-merge (merge commit)";
pub const PR_AUTO_SQUASH: &str = "Enable auto-merge (squash)";
pub const PR_AUTO_REBASE: &str = "Enable auto-merge (rebase)";
pub const PR_DISABLE_AUTO: &str = "Disable auto-merge";
pub const PR_ENQUEUE: &str = "Add to merge queue";
pub const PR_DEQUEUE: &str = "Leave merge queue";
pub const PR_AUTO_WARNING: &str = "GitHub will merge this pull request when its requirements are met. This may happen immediately.";
pub const PR_DISABLE_WARNING: &str =
    "GitHub will stop waiting to merge this pull request automatically.";
pub const PR_ENQUEUE_WARNING: &str =
    "GitHub will use the queue’s merge method and merge when the required checks pass.";
pub const PR_DEQUEUE_WARNING: &str = "GitHub will remove this pull request from the merge queue.";
pub const PR_SCHEDULE_JOB: &str = "Updating merge settings";
pub const PR_SCHEDULE_FAILED: &str = "Could not update merge settings";
