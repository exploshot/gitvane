pub const WINDOW_TITLE: &str = "GitVane";
pub const WORKSPACE_TITLE: &str = "Workspace";
pub const RECENT_TITLE: &str = "Recent repositories";
pub const OPEN_REPOSITORY: &str = "Open repository";
pub const REFRESH: &str = "Refresh";
pub const REFRESHING: &str = "Refreshing…";
pub const REOPEN: &str = "Reopen";
pub const REOPENING: &str = "Opening…";
pub const ATTENTION_TITLE: &str = "Needs your attention";
pub const ATTENTION_CLEAR: &str = "No local changes or conflicts need attention.";
pub const ATTENTION_EMPTY: &str = "Open a repository to see changes and conflicts here.";
pub const ATTENTION_CHECKING: &str = "Checking repositories…";
pub const ATTENTION_STALE: &str = "Open to check again";
pub const ATTENTION_CONFLICTS: &str = "Conflicts";
pub const ATTENTION_CHANGES: &str = "Uncommitted changes";
pub const ATTENTION_BRANCHES: &str = "Branch state";
pub const RECENT_EMPTY: &str = "Open a repository to see local changes and conflicts.";
pub const RESOLVE_CONFLICTS: &str = "Resolve conflicts";
pub const REVIEW_CHANGES: &str = "Review changes";
pub const INSPECT_BRANCHES: &str = "View branches";
pub const DETACHED_BRANCH: &str = "This repository is not on a branch";
pub const LOADING: &str = "Loading repository status…";
pub const CHECKING: &str = "Checking status…";
pub const STALE: &str = "Showing the last saved status.";
pub const CLEAN: &str = "Working tree is clean.";
pub const DETACHED_HEAD: &str = "Detached HEAD";
pub const UNBORN_HEAD: &str = "No commits yet";
pub const NO_UPSTREAM: &str = "No upstream";
pub const UNKNOWN: &str = "—";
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
pub const MESSAGES_TITLE: &str = "Messages";
pub const MESSAGES_EMPTY: &str = "No messages.";
pub const DISMISS: &str = "Dismiss";
pub const RECENT_FAILED: &str = "Could not load recent repositories";
pub const OPEN_FAILED: &str = "The repository could not be opened";
pub const REOPEN_FAILED: &str = "Could not reopen this remote repository";
pub const REOPEN_CONSENT: &str = "Remote deployment needs consent before reopening";
pub const REOPEN_ABANDONED: &str = "Reopen was interrupted";
pub const REOPEN_ALREADY: &str = "This repository is already reopening";
pub const PICKER_PROMPT: &str = "Open repository";
pub const PICKER_FAILED: &str = "The folder picker failed";
pub const RUNTIME_STOPPED: &str = "The repository runtime stopped responding";
pub const NAV_DASHBOARD: &str = "Dashboard";
pub const TAB_DASHBOARD: &str = "Dashboard";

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

pub fn action_in(action: &str, repository: &str) -> String {
    format!("{action} in {repository}")
}
pub const UP_TO_DATE: &str = "Up to date";
