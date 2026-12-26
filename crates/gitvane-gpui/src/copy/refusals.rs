use shared_errors::ssh_transport::{
    SSH_AGENT_UNAVAILABLE, SSH_COMMAND_TIMEOUT, SSH_CONFIG_UNAVAILABLE, SSH_IDENTITY_UNAVAILABLE,
    SSH_LOCAL_USER_UNAVAILABLE, TRANSPORT_PROGRAM_MISSING,
};

use super::*;

pub const REASON_IN_DETAILS: &str = "GitVane could not do this. The technical details say why.";
pub const COMMIT_STOPPED: &str = "The commit was not made.";
pub const SIGNING_STOPPED: &str = "Signing failed.";
pub const HOOK_REFUSED: &str = "A Git hook refused this.";
pub const OPERATION_STOPPED: &str = "The operation did not finish.";
pub const REMOTE_VERSION_DIFFERS: &str =
    "The remote host runs another GitVane version. Update GitVane on both sides.";

pub const SHOWN_REASONS: &[&str] = &[
    git_engine::EMPTY_INDEX,
    AGENT_RUNS_ARTIFACT_STALE,
    BLAME_LINES_OUT_OF_ORDER,
    CI_RUN_TIME_INVALID,
    COMMAND_OUTCOME_INVALID,
    COMPANION_UNAVAILABLE,
    CONNECT_REMOTE_UNAVAILABLE,
    DEPENDENCY_BUMP_PLAN_FAILED,
    DEPENDENCY_POLICY_IDENTITY_MISSING,
    DETAIL_PATH_MISSING,
    DIFF_CONTEXT_INVALID,
    DIFF_CONTEXT_REFUSED,
    FEEDBACK_EMAIL_TOO_LONG,
    FORGE_RUNTIME_UNAVAILABLE,
    INTEGRATIONS_UNAVAILABLE,
    JOB_UNTRACKED,
    LOCAL_REVIEW_FILE_MISSING,
    LOCAL_REVIEW_MISSING,
    MANAGED_COMMAND_VIEW_ONLY,
    MODEL_COOLING_INVALID,
    MULTIPLAN_BUILD_UNAVAILABLE,
    MULTIPLAN_OPEN_PR_UNAVAILABLE,
    OUTBOX_REPLAY_HELD,
    OUTBOX_RESULT_UNEXPECTED,
    PR_ACTION_NO_HEAD,
    PR_ACTION_NO_REPOSITORY,
    PR_ISSUE_REPOSITORY_CLOSED,
    PR_LOCAL_REPOSITORY_CLOSED,
    PR_QUERY_EDIT_STALE,
    PR_STATE_NOT_QUERYABLE,
    REPOSITORY_PATH_UNNAMED,
    REPOSITORY_UNAVAILABLE,
    REPO_PR_LOCAL_INCOMPLETE,
    REPO_PR_LOCAL_SAME_BRANCH,
    REPO_PR_NUMBER_INVALID,
    REPO_SETTINGS_TARGET_VANISHED,
    REVIEW_ACTION_UNHANDLED,
    REVIEW_CHECK_INVALID,
    REVIEW_DRAFT_COMPOSER_OPEN,
    REVIEW_DRAFT_LINE_INVALID,
    REVIEW_FILES_HEAD_MOVED,
    REVIEW_ISSUES_NOT_LINKED,
    REVIEW_PULL_REQUEST_UNAVAILABLE,
    REVIEW_QUEUE_EMPTY,
    REVIEW_RUNTIME_UNAVAILABLE,
    REVIEW_RUN_REPOSITORY_CLOSED,
    REVIEW_SUBMIT_UNCONFIRMED,
    REVIEW_TAB_MISSING,
    REVIEW_THREAD_LINE_INVALID,
    SAVED_NO_ACCOUNT_FOR_SAVE,
    SAVED_VIEW_MISSING,
    SETTINGS_NOT_ATTACHED,
    SETTINGS_STORE_UNAVAILABLE,
    SHORTCUTS_INVALID_CHORD,
    SPACE_NOTHING_CHOSEN,
    SUGGESTION_APPLY_UNLINKED,
    TAB_ID_EXHAUSTED,
    TAB_PATH_NOT_UTF8,
    THREAD_COMPOSE_OPEN,
    THREAD_WRITE_BUSY,
    THREAD_WRITE_UNAVAILABLE,
    THREAD_WRITE_UNCONFIRMED,
    WORKTREE_STATE_MISMATCH,
];

pub const PROVIDER_REFUSED: &str =
    "The provider refused the request. The technical details say why.";
pub const PROVIDER_ACCOUNT_MISSING: &str =
    "This provider account is not connected. Connect it in Settings.";
pub const SIGN_IN_UNMATCHED: &str =
    "The sign-in answer did not match this attempt. Start the sign-in again.";
pub const SIGN_IN_NOT_STARTED: &str = "The sign-in could not be started. Try again.";
pub const PROVIDER_DATA_UNUSABLE: &str =
    "The provider sent data GitVane cannot use. Try again later.";
pub const STACK_MOVED: &str = "The stack changed meanwhile. Reload it.";
pub const REVIEW_MOVED: &str = "The pull request changed meanwhile. Reload it.";
pub const LOCAL_DATA_FAILED: &str = "GitVane could not read or write its local data.";
pub const SANDBOX_NOT_STARTED: &str = "The agent sandbox could not be started.";
pub const SANDBOX_FAILED: &str = "The agent sandbox failed.";
pub const SANDBOX_LEFT_RUNNING: &str = "The agent sandbox could not be shut down completely.";
pub const PUSH_REJECTED_BY_REMOTE: &str =
    "The remote rejected the push. The technical details say why.";
pub const REVIEW_PARTLY_SENT: &str = "The review was only partly sent.";
pub const PLAN_LINK_MISSING: &str =
    "The pull request was created, but linking it to the plan failed.";
pub const DRAFT_LEFT_BEHIND: &str = "The review draft could not be cleaned up.";

pub fn provider_sign_in_again(provider: &str) -> String {
    format!("Sign in to {provider} again in Settings.")
}

pub fn provider_stack_gone(provider: &str) -> String {
    format!("{provider} no longer has this stack.")
}

pub fn relay_refused(status: u16) -> String {
    format!("The GitVane relay refused the request (HTTP {status}).")
}

pub fn cleanup_stopped(path: &str) -> String {
    format!("Cleanup stopped at {}. The technical details say why.", name_of(path))
}

pub fn settings_file_invalid(path: &str) -> String {
    format!("The settings file {} is not valid. The technical details say why.", name_of(path))
}

pub fn not_done(action: &str) -> String {
    format!("{action} was not done. The technical details say why.")
}

pub fn reset_of(branch: &str) -> String {
    format!("The reset of {branch}")
}

pub fn upstream_of(branch: &str) -> String {
    format!("The upstream change of {branch}")
}

pub fn rename_of(branch: &str) -> String {
    format!("The rename of {branch}")
}

pub fn bundle_of(file: &str) -> String {
    format!("The bundle {}", name_of(file))
}

pub fn patch_of(path: &str) -> String {
    format!("The patch of {}", name_of(path))
}

pub fn lock_of(worktree: &str) -> String {
    format!("The lock change of {}", name_of(worktree))
}

pub fn revert_of(oid: &str) -> String {
    format!("The revert of {oid}")
}

pub fn history_edit_of(oid: &str) -> String {
    format!("The history edit of {oid}")
}

pub const PATCH_NOT_APPLIED: &str = "The patch";
pub const HISTORY_PURGE: &str = "The history purge";

pub fn output_note(sentence: &str, line: &str) -> String {
    if line.is_empty() { sentence.to_owned() } else { format!("{sentence} {line}") }
}

pub fn branch_unchanged(branch: &str) -> String {
    format!("Branch {branch} was not changed. The technical details say why.")
}

pub fn transport_note(reason: &str) -> String {
    match reason {
        SSH_IDENTITY_UNAVAILABLE => {
            "The SSH key set for this host is missing or cannot be read.".to_owned()
        }
        SSH_AGENT_UNAVAILABLE => {
            "The SSH agent cannot be reached. Start it, then retry.".to_owned()
        }
        TRANSPORT_PROGRAM_MISSING => "The ssh program was not found on this computer.".to_owned(),
        SSH_CONFIG_UNAVAILABLE => "The SSH configuration could not be read.".to_owned(),
        SSH_LOCAL_USER_UNAVAILABLE => "The local user name could not be found.".to_owned(),
        SSH_COMMAND_TIMEOUT => "The remote host did not answer in time.".to_owned(),
        other => remote_failed(other),
    }
}

pub fn remote_failed(reason: &str) -> String {
    format!("The remote connection failed: {reason}.")
}

pub fn name_of(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some((_, name)) => name,
        None => path,
    }
}

pub fn conflict_note(path: &str, line: &str) -> String {
    format!("{}: {line}", name_of(path))
}
