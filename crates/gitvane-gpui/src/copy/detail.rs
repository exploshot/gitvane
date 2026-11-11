pub const DETAIL_TITLE: &str = "Commit details";
pub const DETAIL_IDLE: &str = "Select a commit to see its details";
pub const DETAIL_LOADING: &str = "Loading commit details…";
pub const DETAIL_LOAD_FAILED: &str = "Could not load the commit details";
pub const DETAIL_COMMIT_MISSING: &str = "Commit unavailable";
pub const DETAIL_COMMIT_MISSING_LINE: &str =
    "This commit is no longer in the loaded history. Select another commit.";
pub const DETAIL_OUTSIDE_WINDOW: &str = "Commit outside the loaded history";
pub const DETAIL_OUTSIDE_WINDOW_LINE: &str =
    "This commit is older than the loaded graph window. Load more history to open it.";
pub const DETAIL_REPOSITORY_UNAVAILABLE: &str = "Repository unavailable";
pub const DETAIL_PATH_MISSING: &str = "A changed file has no path";
pub const DETAIL_NO_FILES: &str = "This commit has no changed files";
pub const DETAIL_ROOT_COMMIT: &str = "Root commit";
pub const DETAIL_MERGE_COMMIT: &str = "Merge commit";
pub const DETAIL_FILE_NOT_IN_DIFF: &str = "The selected file is not in the loaded diff";
pub const JOB_LOADING_DETAIL: &str = "Loading commit details";

pub fn detail_parents(parents: &[String]) -> String {
    format!("Parents: {}", parents.join(", "))
}

pub fn detail_signature(author: &str, date: &str) -> String {
    format!("{author}{}{date}", super::SEPARATOR)
}

pub fn detail_files(count: usize) -> String {
    format!("Changed files ({count})")
}
pub const DETAIL_HISTORY: &str = "History";
pub const DETAIL_BLAME: &str = "Blame";
pub const DETAIL_BACK: &str = "Back to files";
pub const INSPECTOR_COLLAPSE: &str = "»";
pub const INSPECTOR_EXPAND: &str = "«";
pub const DETAIL_VIEW_TREE: &str = "Tree";
pub const DETAIL_VIEW_LIST: &str = "List";
pub const DETAIL_DIRECTORY_COLLAPSED: &str = "▸";
pub const DETAIL_DIRECTORY_EXPANDED: &str = "▾";
pub const DETAIL_STATS_FAILED: &str = "Could not load the line counts";
pub const INSPECTION_LOADING: &str = "Loading…";
pub const INSPECTION_FAILED: &str = "Could not load the file inspection";
pub const INSPECTION_NO_HISTORY: &str = "This file has no history";
pub const INSPECTION_NO_LINES: &str = "This file has no lines";
pub const INSPECTION_BEFORE: &str = "Before";
pub const JOB_LOADING_FILE_HISTORY: &str = "Loading file history";
pub const JOB_LOADING_BLAME: &str = "Loading file blame";
pub const JOB_LOADING_STATS: &str = "Loading line counts";

pub fn inspection_title(mode: &str, path: &str) -> String {
    format!("{mode}{}{path}", super::SEPARATOR)
}

pub const STATS_UNAVAILABLE: &str = "Line counts unavailable";

pub fn stats_truncated(shown: u32, total: u32) -> String {
    format!("Line counts for {shown} of {total} files")
}

pub fn stat_additions(count: u32) -> String {
    format!("+{count}")
}

pub fn stat_deletions(count: u32) -> String {
    format!("−{count}")
}
