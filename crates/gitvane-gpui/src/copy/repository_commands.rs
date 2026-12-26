use super::GRAPH_REF_MENU_SWITCH;
use crate::model::PushName;

pub const COMMAND_FETCH: &str = "Fetch";
pub const COMMAND_PULL: &str = "Pull";
pub const COMMAND_PUSH: &str = "Push";
pub const JOB_FETCHING: &str = "Fetching";
pub const JOB_AUTOMATIC_FETCHING: &str = "Fetching automatically";
pub const JOB_PULLING: &str = "Pulling";
pub const JOB_PUSHING: &str = "Pushing";
pub const JOB_LOADING_COMMAND_OPTIONS: &str = "Loading repository command options";
pub const JOB_SAVING_COMMAND_OPTIONS: &str = "Saving repository command options";
pub const FETCH_FAILED: &str = "Fetch failed";
pub const PULL_FAILED: &str = "Pull failed";
pub const PUSH_FAILED: &str = "Push failed";
pub const PUSH_HOOK_REJECTED: &str = "Push refused by the pre-push hook";
pub const COMMAND_OPTIONS_LOAD_FAILED: &str = "Could not load the repository command options";
pub const COMMAND_OPTIONS_SAVE_FAILED: &str = "Could not save the repository command options";
pub const COMMAND_OUTCOME_INVALID: &str = "The command returned invalid data";
pub const CREDENTIAL_WARNING: &str = "Git credential helper warning";
pub const COMMAND_BUSY: &str = "Another repository command is still running";
pub const COMMAND_OPTIONS_UNAVAILABLE: &str = "Repository command options are not loaded yet";
pub const COMMAND_NO_BRANCH_PULL: &str = "Check out a local branch before pulling";
pub const COMMAND_NO_BRANCH_PUSH: &str = "Check out a local branch before pushing";
pub const COMMAND_NO_REMOTE: &str = "No remote is configured; choose one in the options";
pub const COMMAND_REMOTE_LABEL: &str = "Remote";
pub const COMMAND_PRUNE_LABEL: &str = "Prune deleted remote references";
pub const COMMAND_TAGS_LABEL: &str = "Download tags";
pub const COMMAND_NO_VERIFY_LABEL: &str = "Skip the pre-push hook";
pub const COMMAND_LAST_PULL: &str = "Last pull";
pub const COMMAND_POLICY_LABEL: &str = "Integration policy";
pub const POLICY_FAST_FORWARD_ONLY: &str = "Fast-forward only";
pub const POLICY_MERGE: &str = "Merge upstream changes";
pub const POLICY_REBASE: &str = "Rebase local commits";
pub const FETCH_HINT: &str = "Download new commits and references without changing your branches.";
pub const POLICY_FAST_FORWARD_ONLY_HINT: &str =
    "Refuse to pull unless the branch can fast-forward.";
pub const POLICY_MERGE_HINT: &str = "Merge the upstream into your branch, creating a merge commit.";
pub const PULL_HINT: &str = "Fetch and integrate the current branch's configured upstream.";
pub const PUSH_HINT: &str = "Push the current branch to the remote branch shown above.";
pub const PUSH_ASKS_NAME: &str =
    "The upstream has another name than this branch. Choose where to push.";
pub const PULL_UP_TO_DATE: &str = "Already up to date";
pub const PULL_PAUSED: &str = "Pull paused for conflict resolution";
pub const PULL_CANCELLED: &str = "Pull cancelled";
pub const FETCH_CANCELLED: &str = "Fetch cancelled";
pub const PUSH_CANCELLED: &str = "Push cancelled";
pub const PULL_LEFT_LOCAL_CHANGES: &str = "Pulled, with your uncommitted changes set aside";
pub fn outcome_unknown(operation: &str) -> String {
    unanswered(operation, "history")
}

pub fn outcome_unknown_files(operation: &str) -> String {
    unanswered(operation, "changed files")
}

fn unanswered(operation: &str, check: &str) -> String {
    format!(
        "{operation}: no answer. It may still be running on the remote computer. Check the {check} \
         before you do it again."
    )
}
pub const PULL_CANCEL_FAILED: &str = "Could not cancel the pull";
pub const FETCH_CANCEL_FAILED: &str = "Could not cancel the fetch";
pub const PUSH_CANCEL_FAILED: &str = "Could not cancel the push";
pub const COMMAND_CANCEL_PULL: &str = "Cancel pull";
pub const PULL_REBASE_HINT: &str =
    "Replay local commits on the upstream. A conflict restores the branch.";
pub const PULL_DETACHED: &str = "Check out a local branch before pulling.";
pub const PUSH_DETACHED: &str = "Check out a local branch before pushing.";

pub fn with_hint(label: &str, hint: &str) -> String {
    format!("{label}: {hint}")
}

pub fn push_as(name: PushName, target: &str) -> String {
    match name {
        PushName::Upstream => format!("Push to {target}"),
        PushName::New => format!("Publish as {target}"),
    }
}

pub fn push_refused(reason: &str) -> String {
    format!(
        "{reason} Check the server's rules for this branch, or push to another branch and open \
         a pull request."
    )
}

pub fn command_submit(label: &str, remote: Option<&str>) -> String {
    match remote {
        Some(name) => format!("{label} {name}"),
        None => label.to_owned(),
    }
}

pub fn remote_ref(remote: &str, branch: &str) -> String {
    format!("{remote}/{branch}")
}

pub fn remotes_count_label(count: usize) -> String {
    super::plural(count, "remote", "remotes")
}

pub fn pull_upstream(upstream: &str) -> String {
    format!("Upstream reference: {upstream}")
}

pub fn pull_previous(oid: &str) -> String {
    format!("Previous commit: {oid}")
}

pub fn pull_target(oid: &str) -> String {
    format!("Fetched commit: {oid}")
}
pub const PULL_REFUSED: &str = "Pull refused";
pub const REFUSAL_MISSING_UPSTREAM: &str = "the branch has no upstream";
pub const REFUSAL_UPSTREAM_GONE: &str = "the upstream branch is not on the remote";
pub const PUSH_TARGET_CHANGED: &str = "The push target changed. Check it and push again.";
pub const REFUSAL_DETACHED_HEAD: &str = "HEAD is detached";
pub const REFUSAL_DIRTY_WORKTREE: &str = "the working tree has uncommitted changes";
pub const REFUSAL_OPERATION_IN_PROGRESS: &str = "another operation is in progress";
pub const REFUSAL_DIVERGED: &str = "local and upstream history diverged";
pub const REFUSAL_HEAD_CHANGED: &str = "HEAD changed during the pull";
pub const REFUSAL_UNRELATED_HISTORIES: &str = "histories are unrelated";
pub const PUSH_TRACKING_REF_STALE: &str =
    "Push succeeded, but the local remote-tracking ref is stale. Fetch to refresh it.";

pub fn pull_done(status: &str) -> String {
    format!("Pull finished: {status}")
}

pub fn pull_refusal(reason: &str) -> String {
    format!("{PULL_REFUSED}: {reason}")
}

pub fn git_exit_reason(exit_code: u8, reason: &impl std::fmt::Display) -> String {
    let reason = reason.to_string();
    if reason.is_empty() {
        format!("Git stopped with status {exit_code} and gave no reason. Try again.")
    } else {
        reason
    }
}

pub const REASON_HOST_KEY: &str = "the host key is not trusted";
pub const REASON_UNREACHABLE: &str = "the host could not be reached";
pub const REASON_SSH_KEY: &str = "the SSH key was not accepted";
pub const REASON_SIGN_IN: &str = "sign-in was refused";

pub fn sign_in_refused(host: &str, account: Option<&str>) -> String {
    let account = account.map(|name| format!(" as {name}")).into_iter().collect::<String>();
    format!("{host} refused the sign-in{account}. Reconnect the account or check its access.")
}

pub fn failed_because(summary: &str, reason: &str) -> String {
    format!("{summary}: {reason}")
}

pub fn remote_failure_detail(remote: &str, error: &impl std::fmt::Display) -> String {
    format!("{remote}: {error}")
}

pub fn fetch_done(remote: &str, updates: usize) -> String {
    format!("Fetched {remote}: {}", super::plural(updates, "reference update", "reference updates"))
}

pub fn push_done(branch: &str, remote: &str) -> String {
    format!("Pushed {branch} to {remote}")
}

pub fn push_ignored_hook(path: &str) -> String {
    format!("The '{path}' hook was ignored because it's not set as executable.")
}

pub fn command_options_of(label: &str) -> String {
    format!("{label} options")
}

pub fn with_shortcut(label: &str, chord: &str) -> String {
    format!("{label} ({chord})")
}

pub const TOOLBAR_COMMIT: &str = "Commit";
pub const BRANCH_MENU: &str = "Branch actions";
pub const NETWORK_MENU: &str = "Remote repository actions";
pub const MENU_NEW_BRANCH: &str = "New branch…";
pub const MENU_REBASE_INTERACTIVE: &str = "Rebase interactively…";
pub const MENU_COMPARE_WITH_CURRENT: &str = "Compare with current commit";
pub const COMPARE_NEEDS_REVISIONS: &str = "Enter both revisions to compare";
pub const COMPARE_REVISION_TOO_LONG: &str = "That revision is too long";
pub const COMPARE_NEEDS_COMMIT: &str = "Select a commit to compare with the current HEAD";
pub const MENU_DELETE_BRANCH: &str = "Delete branch…";
pub const VIEW_HISTORY: &str = "History";
pub const VIEW_MENU: &str = "More repository views";
pub const VIEW_PRS: &str = "PRs";
pub const SWITCH_REPOSITORY: &str = "Switch repository";
pub const SWITCHER_CHECKOUT: &str = "Check out branch";
pub const BRANCH_SWITCHER_HINT: &str = "Local branches · branches in use open their worktree.";

pub fn repository_switcher_tooltip(name: &str, path: &str) -> String {
    format!("{SWITCH_REPOSITORY}\n{name}\n{}", super::home_relative(path))
}

pub fn branch_switcher_tooltip(label: &str) -> String {
    format!("{GRAPH_REF_MENU_SWITCH}\n{label}")
}

pub fn worktree_choice_tooltip(name: &str, path: &str) -> String {
    format!("{name}\n{}", super::home_relative(path))
}
pub const REMOTES_SWITCHER_TOOLTIP: &str = "Remotes";
pub const BRANCH_DETACHED: &str = "detached";
pub const BRANCHES_LABEL: &str = "Branches";
pub const NO_REMOTES: &str = "No remotes";
pub const NO_BRANCHES: &str = "No branches";

pub const REJECTED_PUSH_TITLE: &str = "Push needs your attention";
pub const REJECTED_PUSH_LOADING: &str = "Comparing the remote branch…";
pub const REJECTED_PUSH_UNKNOWN: &str = "The remote branch could not be compared.";
pub const REJECTED_PUSH_OWN: &str =
    "The remote commits are only older versions of your own commits. No commits would be lost.";
pub const REJECTED_PUSH_PULL: &str = "Pull and push again";
pub const REJECTED_PUSH_OVERWRITE: &str = "Overwrite the remote branch";

pub fn rejected_push_count(remote: &str, branch: &str, total: usize, lost: usize) -> String {
    format!(
        "{remote}/{branch} has {} that you do not have. {} will be lost on the remote, \
         which cannot be undone here.",
        remote_commit_count(total),
        remote_commit_count(lost)
    )
}

pub fn rejected_push_cut(remote: &str, branch: &str, at_least: usize) -> String {
    let loss = match at_least {
        0 => format!("How much would be lost on {remote}/{branch} is not known."),
        count => {
            format!("At least {} will be lost on {remote}/{branch}.", remote_commit_count(count))
        }
    };
    format!("{loss} Older commits are not here: fetch the full history first.")
}

fn remote_commit_count(count: usize) -> String {
    let limit = git_engine::PUSH_LOSS_MAX_COMMITS;
    if count > limit {
        format!("more than {limit} commits")
    } else {
        super::plural(count, "commit", "commits")
    }
}

pub fn rejected_push_commit(oid: &str, commit: &shared_types::RemoteOnlyCommit) -> String {
    let author = &commit.author;
    let subject = &commit.subject;
    if commit.would_be_lost {
        format!("{oid}  {subject} · {author} · would be lost")
    } else {
        format!("{oid}  {subject} · {author}")
    }
}

pub const REJECTED_PUSH_PULL_OWN: &str = "This brings the older versions of your commits back.";

pub fn rejected_push_deleted(remote: &str, branch: &str) -> String {
    format!("{remote}/{branch} does not exist any more.")
}

pub fn rejected_push_protected(remote: &str, branch: &str) -> String {
    format!("{remote} protects {branch}. Use a pull request instead.")
}

pub fn rejected_push_default_branch(remote: &str, branch: &str) -> String {
    format!("{branch} is the default branch on {remote}. Use a pull request instead.")
}

pub const REJECTED_PUSH_DEFAULT_BRANCH_UNKNOWN: &str =
    "GitVane could not tell whether this is the default branch, so overwrite is unavailable.";

pub const REJECTED_PUSH_EXPAND_FIRST: &str =
    "More commits would be lost than are listed below. Expand the list first.";

pub const REJECTED_PUSH_PROTECTION_UNKNOWN: &str =
    "GitVane could not check whether this branch is protected";
pub const REJECTED_PUSH_NO_PROVIDER: &str = "no provider is available";
pub const REJECTED_PUSH_NOT_LINKED: &str = "this repository is not linked to a signed-in provider";
pub const REJECTED_PUSH_UNVERIFIED: &str =
    "the link to the provider could not be verified; check the sign-in";
pub const REJECTED_PUSH_NO_TARGET: &str =
    "Pull is unavailable: the remote branch and commit could not be determined.";

pub fn rejected_push_protection_unknown(reason: &str) -> String {
    format!("{REJECTED_PUSH_PROTECTION_UNKNOWN}: {reason}")
}

pub fn rejected_push_more(total: usize, listed: usize) -> String {
    let limit = git_engine::PUSH_LOSS_MAX_COMMITS;
    if total > limit {
        format!("more than {} more commits", limit - listed)
    } else {
        super::plural(total - listed, "more commit", "more commits")
    }
}

pub const REJECTED_PUSH_UNSUPPORTED: &str =
    "This provider does not support branch protection checks";

pub const REJECTED_PUSH_PULL_WITH: &str = "Pull with";
pub const REJECTED_PUSH_MERGE: &str = "Merge";
pub const REJECTED_PUSH_REBASE: &str = "Rebase";
pub const REJECTED_PUSH_REMOTE_CHANGED: &str =
    "The remote branch changed again. Review the updated commits before retrying.";
pub const REJECTED_PUSH_FF_ONLY: &str =
    "Git is configured with pull.ff=only. Diverged branches cannot be pulled with this policy.";

pub fn rejected_push_policy(policy: &str) -> String {
    format!("Git pull policy: {policy}")
}

pub fn rejected_push_limit(limit: usize) -> String {
    format!(
        "Only the first {limit} commits that would be lost are listed. Overwriting drops all of them."
    )
}

pub fn push_locks_unchecked(host: Option<&str>, reason: &str) -> String {
    match host {
        Some(host) => format!("Could not check locks on {host}: {reason}"),
        None => format!("Could not check locks: {reason}"),
    }
}

pub const COMMAND_UNSHALLOW: &str = "Fetch full history";
pub const HISTORY_CUT_ROW: &str = "Older commits are not here: this repository is shallow";
pub const HISTORY_CUT_LOAD_FAILED: &str = "Could not check where the history starts";
