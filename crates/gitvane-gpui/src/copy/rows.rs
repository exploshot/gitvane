pub const RECENT_TITLE: &str = "Recent repositories";
pub const RECENT_EMPTY: &str = "Open a repository to see local changes and conflicts.";
pub const OPEN: &str = "Open";
pub const REOPEN: &str = "Reopen";
pub const REOPENING: &str = "Opening…";
pub const REMOVE_RECENT: &str = "Remove from recents";
pub const UNDO_REMOVE: &str = "Undo";
pub const LOADING: &str = "Loading repository status…";
pub const CHECKING: &str = "Checking status…";
pub const STALE: &str = "Showing the last saved status.";
pub const CLEAN: &str = "Working tree is clean.";
pub const DETACHED_HEAD: &str = "Detached HEAD";
pub const UNBORN_HEAD: &str = "No commits yet";
pub const NO_UPSTREAM: &str = "No upstream";
pub const UNKNOWN: &str = "—";
pub const UP_TO_DATE: &str = "Up to date";
pub const REMOTE_CLOSED: &str = "Remote session is closed.";
pub const REMOTE_SESSION_EXPIRED: &str = "Remote session expired.";
pub const REMOTE_HOST_UNREACHABLE: &str = "Remote host is unreachable.";
pub const UNAVAILABLE_BADGE: &str = "Unavailable";
pub const ATTENTION_BADGE: &str = "Needs attention";
pub const MISSING_PATH: &str =
    "This folder no longer exists. Remove it from recents or choose it again.";
pub const INVALID_REPOSITORY: &str = "This folder is no longer a Git repository.";
pub const PERMISSION_DENIED: &str = "GitVane cannot read this folder.";
pub const IDENTITY_CHANGED: &str = "This folder now holds a different repository.";
pub const ACCESS_NEEDED: &str = "Access not granted. Reopen this repository to continue.";
pub const ACCESS_UNAVAILABLE: &str = "Repository access is unavailable";
pub const STATUS_UNAVAILABLE: &str = "Repository status is unavailable.";
pub const NOT_CHECKED: &str = "Status not checked";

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

pub const SEARCH_PLACEHOLDER: &str = "Search recent repositories";
pub const SHOW_ALL: &str = "All repositories";
pub const SHOW_PREVIEW: &str = "Show fewer";
pub const COLUMN_BRANCH: &str = "Branch";
pub const COLUMN_CHANGES: &str = "Changes";
pub const COLUMN_SYNC: &str = "Sync";
pub const PILL_STATUS_ISSUES: &str = "Status issues";
pub const PILL_ATTENTION_ONLY: &str = "Needs attention";
pub const EMPTY_NO_MATCHES: &str = "No repositories match your search.";
pub const EMPTY_LOADING: &str = "Loading recent repositories…";
pub const EMPTY_STATUS_CLEAR: &str = "No repositories have status issues.";
pub const EMPTY_ATTENTION_CHECKING: &str = "Checking which repositories need attention…";
pub const EMPTY_ATTENTION_CLEAR: &str = "No local changes or conflicts need attention.";
pub const EMPTY_ATTENTION_PARTIAL: &str = "No changes or conflicts in the repositories we checked.";
pub const EMPTY_ATTENTION_UNAVAILABLE: &str = "No repository could be checked for attention.";
pub const SEPARATOR: &str = " · ";
pub const OPENED_FORMAT: &str = "%b %-d, %Y";
pub const CHECKED_FORMAT: &str = "%-I:%M %p";

pub fn opened_at(date: &str) -> String {
    format!("Last opened {date}")
}

pub fn checked_at(time: &str) -> String {
    format!("Checked {time}")
}
