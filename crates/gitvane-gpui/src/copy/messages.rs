use shared_errors::AutomaticFetchQuestion;
use shared_types::text_safety::escape_control;
pub const MESSAGES_TITLE: &str = "Messages";
pub const MESSAGES_EMPTY: &str = "No messages";
pub const TOAST_DISMISS: &str = "Dismiss notification";
pub const TOAST_DETAILS: &str = "Technical details";
pub const REASON_IN_DETAILS: &str = "GitVane could not do this. The technical details say why.";
pub const OPEN_SIGN_ON_PAGE: &str = "Open sign-on page";
pub const OPEN_WORK_FOLDER_SETTING: &str = "Open setting";
pub const GUEST_IMAGE_REFUSED: &str =
    "GitHub's package store refused to hand out GitVane's guest image; try again later.";
pub const GUEST_IMAGE_UNREACHABLE: &str =
    "GitVane's guest image cannot be downloaded: check the network.";
pub const GUEST_IMAGE_NOT_THERE: &str = "GitVane's guest image is not in GitHub's package store.";

pub const COMMIT_STOPPED: &str = "The commit was not made.";
pub const SIGNING_STOPPED: &str = "Signing failed.";
pub const HOOK_REFUSED: &str = "A Git hook refused this.";
pub const REMOVED_FROM_RECENTS: &str = "Repository removed from recents.";
pub const RECENT_FAILED: &str = "Could not load recent repositories";
pub const WATCH_FAILED: &str = "Repository changes could not be watched";
pub const STATUS_MEMO_FAILED: &str = "Repository status could not be refreshed";
pub const STATUS_READ_FAILED: &str = "Repository status could not be read";
pub const OPERATION_READ_FAILED: &str = "Repository operation state could not be read";
pub const RESTORE_REPORTED: &str = "Repository access could not be restored";
pub const OPEN_FAILED: &str = "The repository could not be opened";
pub const TAB_SESSION_SAVE_FAILED: &str = "The open repository tabs could not be saved";
pub const TAB_SESSION_RESTORE_FAILED: &str = "The saved repository tabs could not be read";
pub const TAB_RESTORE_UNAVAILABLE: &str = "A saved repository tab could not be reopened";
pub const GRANT_RESTORE_FAILED: &str = "Repository access could not be restored for the saved tabs";
pub const JOB_RESTORING_ACCESS: &str = "Restoring repository access";
pub const TAB_RESTORE_UNSUPPORTED: &str = "A saved tab could not be shown and was kept unchanged";
pub const TAB_ID_EXHAUSTED: &str = "No free tab id is left in the saved tab session";
pub const TAB_PATH_NOT_UTF8: &str = "The repository path cannot be saved in the tab session";
pub const ATTENTION_ROW_MISSING: &str = "The repository is no longer in the recent list";
pub const ATTENTION_OPEN_FAILED: &str = "The repository could not be opened for review";
pub const REOPEN_FAILED: &str = "Could not reopen this remote repository";
pub const REOPEN_CONSENT: &str = "Remote deployment needs consent before reopening";
pub const REOPEN_ARTIFACT_MISMATCH: &str = "The remote daemon artifact does not match this client";
pub const REDEPLOY_DAEMON: &str = "Redeploy daemon";
pub const REOPEN_ABANDONED: &str = "Reopen was interrupted";
pub const REOPEN_NO_RECONNECT: &str = "This tab has no reconnect record, so it cannot be reopened";
pub const REOPEN_ALREADY: &str = "This repository is already reopening";
pub const RELOCATE_FAILED: &str = "Could not relocate the repository";
pub const RELOCATE_PROMPT: &str = "Locate repository";
pub const REMOVE_FAILED: &str = "Could not remove the repository from recents";
pub const RECENT_RECORD_FAILED: &str = "Could not add the remote repository to recents";
pub const REMOTE_RECENT_READ_FAILED: &str = "Could not read the recent remote repositories";
pub const RESTORE_FAILED: &str = "Could not restore the repository to recents";
pub const PICKER_FAILED: &str = "The folder picker failed";
pub const RUNTIME_STOPPED: &str = "The repository runtime stopped responding";
pub const LFS_FILES_LEFT_AS_POINTERS: &str =
    "Some Git LFS files were not downloaded and stayed pointers";
pub const REMOVED_WITHOUT_UNDO: &str =
    "Removed from recents; undo is unavailable because the dashboard closed";
pub const MESSAGE_SOURCE_OPERATION: &str = "Operation";
pub const MESSAGE_SOURCE_APPLICATION: &str = "Application";
pub const CLEAR_ALL: &str = "Clear all";
pub const DISMISS_MESSAGE: &str = "Dismiss message";
pub const COPY_DETAIL: &str = "Copy detail";
pub const ACTION_RUNNING: &str = "Working…";
pub const MESSAGE_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
pub const REPEAT_SUFFIX: &str = "×";
pub const TOAST_UNAVAILABLE: &str = "The notification is no longer available.";
pub const COPY_UNAVAILABLE: &str = "The message is no longer available to copy.";

pub fn automatic_fetch_paused(
    repository: &str,
    remote: &str,
    reason: Option<&str>,
    hand_fetch_helps: bool,
) -> String {
    let reason = reason.map(|reason| format!(": {reason}")).into_iter().collect::<String>();
    let next_step = if hand_fetch_helps {
        "Fetch this remote by hand to continue."
    } else {
        "Open the technical details and check the host key as described there."
    };
    format!("Automatic fetch paused for {repository} / {remote}{reason}. {next_step}")
}

pub const FETCH_NOW: &str = "Fetch now";

pub const FETCH_AUTOMATICALLY: &str = "Fetch automatically";
pub const FETCH_ONLY_BY_HAND: &str = "Only by hand";
pub const AUTOMATIC_FETCH_NOT_SAVED: &str = "Your choice for automatic fetch was not saved.";
pub const AUTOMATIC_FETCH_NOT_READ: &str = "Your choices for automatic fetch could not be read.";
const PASSWORD_MANAGER_MARKER: &str = "1password";

pub fn automatic_fetch_question(repository: &str, remote: &str) -> String {
    format!("Fetch {repository} / {remote} automatically?")
}

pub fn automatic_fetch_question_detail(question: &AutomaticFetchQuestion) -> String {
    let mut lines = vec![escape_control(&question.address)];
    if let Some(agent) = &question.agent {
        lines.push(if agent.to_ascii_lowercase().contains(PASSWORD_MANAGER_MARKER) {
            "1Password may ask you to approve the key.".to_owned()
        } else {
            format!("Your SSH agent may ask you to approve the key: {}", escape_control(agent))
        });
    }
    if let Some(command) = &question.command {
        lines.push(format!("This remote runs its own command: {}", escape_control(command)));
    }
    if let Some(route) = &question.route {
        lines.push(format!("Your SSH settings reach it through: {}", escape_control(route)));
    }
    lines.join("\n")
}

pub fn remote_fetched_by_hand(address: &str) -> String {
    format!("{address} (fetched only by hand)")
}

pub fn automatic_fetch_refused(repository: &str, remote: &str) -> String {
    format!("Automatic fetch skips {repository} / {remote}. You can still fetch it by hand.")
}

pub fn repository_source(source: &str, label: &str) -> String {
    format!("{source} · {label}")
}

pub fn toast_more(count: usize) -> String {
    format!("+{count} more")
}

pub const MARKDOWN_LINK_OPEN_FAILED: &str = "Could not open the link";
