pub const SHOW_ALL_REPOSITORIES: &str = "Show all repositories";
pub const SHOW_FEWER: &str = "Show fewer";
pub const RECENT_TITLE: &str = "Recent repositories";
pub const RECENT_EMPTY: &str = "No recent repositories";
pub const RECENT_EMPTY_DETAIL: &str = "Open a local repository to get started.";
pub const OPEN: &str = "Open";
pub const RESUME: &str = "Resume";
pub const CURRENT: &str = "Current";
pub const REOPEN: &str = "Reopen";
pub const REMOVE_RECENT: &str = "Remove from recents";
pub const UNDO_REMOVE: &str = "Undo";
pub const CLEAN: &str = "Working tree is clean.";
pub const DETACHED_HEAD: &str = "Detached HEAD";
pub const NO_UPSTREAM: &str = "No upstream";
pub const UNKNOWN: &str = "—";
pub const UP_TO_DATE: &str = "Up to date";
pub const REMOTE_CLOSED: &str = "Remote session is closed.";
pub const REMOTE_LIVE: &str = "Remote session is open.";
pub const REMOTE_SESSION_EXPIRED: &str = "Remote session expired.";
pub const REMOTE_HOST_UNREACHABLE: &str = "Remote host is unreachable.";
pub const REMOTE_REPOSITORY_UNSUPPORTED: &str =
    "This is not available for remote repositories yet.";
pub const MISSING_PATH: &str =
    "This folder no longer exists. Remove it from recents or choose it again.";
pub const INVALID_REPOSITORY: &str = "This folder is no longer a Git repository.";
#[cfg(target_os = "macos")]
pub const PERMISSION_DENIED: &str = "macOS blocked access to this location. Allow GitVane under System Settings > Privacy & Security > Files and Folders (Removable Volumes), then reopen the repository.";
#[cfg(not(target_os = "macos"))]
pub const PERMISSION_DENIED: &str = "GitVane cannot read this folder.";
pub const IDENTITY_CHANGED: &str = "This folder now holds a different repository.";
pub const ACCESS_NEEDED: &str = "Access not granted. Reopen this repository to continue.";
pub const ACCESS_RESTORE_FAILED: &str =
    "Access could not be restored. Reopen this repository to continue.";
pub const RESTORE_TIMED_OUT: &str =
    "Restoring access timed out. Reopen this repository to continue.";
pub const ACCESS_UNAVAILABLE: &str = "Repository access is unavailable";
pub const STATUS_UNAVAILABLE: &str = "Repository status is unavailable.";
pub const NOT_CHECKED: &str = "Status not checked";
pub const OPEN_TAB: &str = "From open tab";
pub const OPENED_FORMAT: &str = "%b %-d, %Y";
pub const JOB_CHECKING_STATUS: &str = "Checking repository status";
pub const JOB_REOPENING_REMOTE: &str = "Reopening remote repository";

pub const COMMIT_LIST_LABEL: &str = "Commits";

pub fn commit_row_name(short: &str, summary: &str, author: &str) -> String {
    format!("{short} {summary}, {author}")
}

pub fn hunk_action_name(action: &str, hunk: usize) -> String {
    format!("{action}, hunk {}", hunk + 1)
}

pub fn changed_files(count: usize) -> String {
    match count {
        1 => "1 changed file".to_owned(),
        _ => format!("{count} changed files"),
    }
}

pub fn conflict_files(count: usize) -> String {
    match count {
        1 => "1 conflict".to_owned(),
        _ => format!("{count} conflicts"),
    }
}

pub fn ahead(count: u32) -> String {
    format!("{count} ahead")
}

pub fn behind(count: u32) -> String {
    format!("{count} behind")
}

pub fn ahead_arrow(count: u32) -> String {
    format!("{}{count}", super::AHEAD_PREFIX)
}

pub fn behind_arrow(count: u32) -> String {
    format!("{}{count}", super::BEHIND_PREFIX)
}

pub const SEARCH_PLACEHOLDER: &str = "Filter repositories by name or path";
pub const COLUMN_BRANCH: &str = "Branch";
pub const COLUMN_CHANGES: &str = "Changes";
pub const COLUMN_SYNC: &str = "Sync";
pub const COLUMN_REPOSITORY: &str = "Repository";
pub const COLUMN_ACTION: &str = "Open / last checked";
pub const STATUS_FILTER: &str = "Repository status";
pub const EMPTY_NO_MATCHES: &str = "No repositories match your search.";
pub const EMPTY_STATUS_CLEAR: &str = "No repositories to show.";
pub const SEPARATOR: &str = " · ";
pub const CHECKED_FORMAT: &str = "%-I:%M %p";

pub fn last_opened(date: &str) -> String {
    format!("Last opened {date}")
}

pub fn filter_pill(label: &str, count: usize) -> String {
    format!("{label}{SEPARATOR}{count}")
}

pub fn checked_at(time: &str) -> String {
    format!("Checked {time}")
}

pub fn show_all(count: usize) -> String {
    format!("Show all ({count})")
}
