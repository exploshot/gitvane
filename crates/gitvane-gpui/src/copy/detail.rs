pub const DETAIL_TITLE: &str = "Commit details";
pub const DETAIL_IDLE: &str = "Select a commit to see its details";
pub const DETAIL_LOAD_FAILED: &str = "Could not load the commit details";
pub const DETAIL_COMMIT_MISSING: &str = "Commit unavailable";
pub const DETAIL_COMMIT_MISSING_LINE: &str =
    "This commit is no longer in the loaded history. Select another commit.";
pub const DETAIL_OUTSIDE_WINDOW: &str = "Commit outside the loaded history";
pub const DETAIL_OUTSIDE_WINDOW_LINE: &str =
    "This commit is older than the loaded graph window. Load more history to open it.";
pub const DETAIL_PATH_MISSING: &str = "A changed file has no path";
pub const DETAIL_NO_FILES: &str = "This commit has no changed files";
pub const DETAIL_COMMIT_LABEL: &str = "commit";
pub const DETAIL_PARENT_LABEL: &str = "parent";
pub const DETAIL_ROOT_PARENT: &str = "root commit";
pub const DETAIL_ROOT_DIFF: &str = "First commit — all files are additions against an empty tree.";
pub const DETAIL_SELECTED_GUIDANCE: &str =
    "History indexing will reveal it if reachable. You can also select another commit.";
pub const HASH_PREVIOUS: &str = "Previous commit";
pub const HASH_MERGED: &str = "Merged commit";
pub const HASH_PREVIOUS_HINT: &str =
    "The previous commit on the receiving branch. The diff below compares against this commit.";
pub const HASH_MERGED_HINT: &str = "The tip of another history brought into this merge.";
pub const HASH_MERGE_EXPLANATION: &str =
    "This merge combines histories. The diff below compares with Previous commit.";
pub const HASH_REVEAL: &str = "Show commit in History";
pub const HASH_COPY: &str = "Copy full commit hash";
pub const RELATIVE_MINUTE_AGO: &str = "1 minute ago";
pub const RELATIVE_HOUR_AGO: &str = "1 hour ago";
pub const RELATIVE_YESTERDAY: &str = "yesterday";
pub const RELATIVE_SECONDS: &str = "seconds";
pub const RELATIVE_MINUTES: &str = "minutes";
pub const RELATIVE_HOURS: &str = "hours";
pub const RELATIVE_DAYS: &str = "days";
pub const ANONYMOUS_INITIALS: &str = "?";
pub const DETAIL_FILE_NOT_IN_DIFF: &str = "The selected file is not in the loaded diff";
pub const JOB_LOADING_DETAIL: &str = "Loading commit details";

pub fn detail_committed(when: &str) -> String {
    format!("committed {when}")
}

pub const TOOLTIP_LINE_BREAK: &str = "\n";

pub fn hash_reveal_tooltip(explanation: Option<&str>, sha: &str) -> String {
    let lines: Vec<&str> = explanation.into_iter().chain([HASH_REVEAL, sha]).collect();
    lines.join(TOOLTIP_LINE_BREAK)
}

pub fn hash_copy_tooltip(sha: &str) -> String {
    format!("{HASH_COPY}{TOOLTIP_LINE_BREAK}{sha}")
}

pub fn relative_plural(amount: i64, unit: &str) -> String {
    format!("{amount} {unit} ago")
}

pub const DETAIL_FILES_EYEBROW: &str = "CHANGED FILES";

pub fn detail_files(count: usize) -> String {
    super::plural(count, "file changed", "files changed")
}
pub const DETAIL_HISTORY: &str = "History";
pub const DETAIL_BLAME: &str = "Blame";
pub const INSPECTOR_COLLAPSE: &str = "»";
pub const INSPECTOR_EXPAND: &str = "«";
pub const DETAIL_VIEW_TREE: &str = "Tree";
pub const DETAIL_VIEW_LIST: &str = "List";
pub const DETAIL_DIRECTORY_COLLAPSED: &str = "▸";
pub const DETAIL_DIRECTORY_EXPANDED: &str = "▾";
pub const DETAIL_STATS_FAILED: &str = "Could not load the line counts";
pub const INSPECTION_FAILED: &str = "Could not load the file inspection";
pub const INSPECTION_NO_HISTORY: &str = "This file has no history";
pub const INSPECTION_NO_LINES: &str = "This file has no lines";
pub const BLAME_LINE_NUMBER_OVERFLOW: &str = "A blame line number exceeds the supported range";
pub const BLAME_LINES_OUT_OF_ORDER: &str = "The blame lines are not numbered in order";
pub const BLAME_THIS_COMMIT: &str = "This commit";
pub const BLAME_BEFORE_HISTORY: &str = "Older than the history here";
pub const BLAME_SHOW_COMMIT: &str = "Show commit";
pub const BLAME_NEEDS_TARGET: &str = "Blame needs a selected file at a known commit";
pub const BLAME_NEEDS_REPOSITORY: &str = "Blame needs this repository cloned locally";
pub const BLAME_BEFORE_CHANGE: &str = "Blame before this change";
pub const JOB_LOADING_FILE_HISTORY: &str = "Loading file history";
pub const JOB_LOADING_BLAME: &str = "Loading file blame";
pub const JOB_LOADING_STATS: &str = "Loading line counts";

pub const STATS_UNAVAILABLE: &str = "—";
pub const STATS_PENDING: &str = "…";
pub const STATS_BINARY: &str = "bin";
pub const STATS_PENDING_REASON: &str = "Counting changed lines in the background";
pub const STATS_UNAVAILABLE_PROVIDER: &str =
    "The provider did not report line counts for this file";

pub fn stats_truncated(shown: u32, total: u32) -> String {
    format!("Line counts for {shown} of {total} files")
}

pub fn stat_additions(count: u32) -> String {
    format!("+{count}")
}

pub fn stat_deletions(count: u32) -> String {
    format!("−{count}")
}

pub fn stat_lfs(bytes: u64) -> String {
    format!("LFS {}", super::diff::image_bytes(bytes))
}
