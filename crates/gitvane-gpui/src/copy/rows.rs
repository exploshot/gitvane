use crate::symbols::{AHEAD_PREFIX, BEHIND_PREFIX};
pub const SHOW_ALL_REPOSITORIES: &str = "Show all repositories";
pub const SHOW_FEWER: &str = "Show fewer";
pub const RECENT_EMPTY: &str = "No recent repositories";
pub const RECENT_EMPTY_DETAIL: &str = "Open a local repository to get started.";
pub const RESUME: &str = "Resume";
pub const CURRENT: &str = "Current";
pub const REOPEN: &str = "Reopen";
pub const REMOVE_RECENT: &str = "Remove from recents";
pub const UNDO_REMOVE: &str = "Undo";
pub const DETACHED_HEAD: &str = "Detached HEAD";
pub const JUJUTSU_HEAD: &str = "Jujutsu, read only";
pub const JUJUTSU_REFUSAL: &str =
    "this repository is managed by Jujutsu and GitVane only reads it; use jj";
pub const LORE_HEAD: &str = "Lore, read only";
pub const NO_UPSTREAM: &str = "No upstream";
pub const SYNCHRONIZED: &str = "Synchronized";
pub const REMOTE_CLOSED: &str = "Remote session is closed.";
pub const REMOTE_SESSION_EXPIRED: &str = "Remote session expired.";
pub const REMOTE_HOST_UNREACHABLE: &str = "Remote host is unreachable.";
pub const REMOTE_REPOSITORY_UNSUPPORTED: &str =
    "This is not available for remote repositories yet.";
pub const MISSING_PATH: &str = "This folder or the main repository of this worktree no longer exists. Remove it from recents or choose it again.";
pub const INVALID_REPOSITORY: &str = "This folder is no longer a Git repository.";
#[cfg(target_os = "macos")]
pub const PERMISSION_DENIED: &str = "macOS blocked access to this folder. Allow GitVane under System Settings > Privacy & Security > Files and Folders, then open it again.";
#[cfg(not(target_os = "macos"))]
pub const PERMISSION_DENIED: &str =
    "GitVane cannot read this folder. Check that your user may read it, then open it again.";
#[cfg(target_os = "macos")]
pub fn folder_denied(path: impl AsRef<std::path::Path>) -> String {
    format!(
        "macOS blocked access to {}. Allow GitVane under System Settings > Privacy & Security > Files and Folders, then open it again.",
        super::home_relative(opened_folder(path.as_ref()))
    )
}
#[cfg(not(target_os = "macos"))]
pub fn folder_denied(path: impl AsRef<std::path::Path>) -> String {
    format!(
        "GitVane cannot read {}. Check the folder's permissions, then open it again.",
        super::home_relative(opened_folder(path.as_ref()))
    )
}
fn opened_folder(path: &std::path::Path) -> &std::path::Path {
    match path.ancestors().find(|part| part.ends_with(".git")).and_then(std::path::Path::parent) {
        Some(folder) => folder,
        None => path,
    }
}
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
pub const DAY_FORMAT: &str = "%-d %B";
pub const JOB_CHECKING_STATUS: &str = "Checking repository status";
pub const JOB_REOPENING_REMOTE: &str = "Reopening remote repository";

pub const COMMIT_LIST_LABEL: &str = "Commits";

pub fn commit_row_name(short: &str, summary: &str, author: &str) -> String {
    format!("{short} {summary}, {author}")
}

pub fn changed_files(count: usize) -> String {
    super::plural(count, "changed file", "changed files")
}

pub fn conflict_files(count: usize) -> String {
    super::plural(count, "conflict", "conflicts")
}

pub fn ahead(count: u32) -> String {
    format!("{count} ahead")
}

pub fn ahead_arrow(count: u32) -> String {
    format!("{}{count}", AHEAD_PREFIX)
}

pub fn behind_arrow(count: u32) -> String {
    format!("{}{count}", BEHIND_PREFIX)
}

pub const SEARCH_PLACEHOLDER: &str = "Filter by name or path";
pub const COLUMN_BRANCH: &str = "Branch";
pub const EMPTY_NO_MATCHES: &str = "No repositories match your search.";
pub const CHECKED_FORMAT: &str = "%-I:%M %p";

pub fn last_opened(date: &str) -> String {
    format!("Last opened {date}")
}

pub fn checked_at(time: &str) -> String {
    format!("Checked {time}")
}

pub fn show_all(count: usize) -> String {
    format!("Show all ({count})")
}
