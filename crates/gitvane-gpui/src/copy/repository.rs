pub const SECTION_BRANCHES: &str = "Branches";
pub const SECTION_REMOTES: &str = "Remotes";
pub const SECTION_TAGS: &str = "Tags";
pub const TAGS_UNAVAILABLE: &str = "Tags unavailable";
pub const TAGS_LOAD_FAILED: &str = "Could not read the repository tags";
pub const SECTION_STASHES: &str = "Stashes";
pub const SIDEBAR_FILTER_PLACEHOLDER: &str = "Filter refs";
pub const SIDEBAR_EMPTY: &str = "No matching refs";
pub const SIDEBAR_EMPTY_DETAIL: &str = "Clear the filter to see every branch, tag and stash.";
pub const OPERATION_MERGE: &str = "Merge in progress";
pub const OPERATION_REBASE: &str = "Rebase in progress";
pub const OPERATION_CHERRY_PICK: &str = "Cherry-pick in progress";
pub const BACK_TO_DASHBOARD: &str = "Dashboard";
pub const REPOSITORY_LOADING: &str = "Loading repository…";
pub const JOB_LOADING_REPOSITORY: &str = "Loading repository";
pub const REPOSITORY_LOAD_FAILED: &str = "Could not load the repository";
pub const REPOSITORY_WATCH_FAILED: &str = "Repository changes are no longer tracked";
pub const REPOSITORY_UNAVAILABLE: &str = "Repository unavailable";
pub const JOB_LOADING_HISTORY: &str = "Loading commit history";
pub const HISTORY_LOAD_FAILED: &str = "Could not load the commit history";
pub const HISTORY_SEARCH_PLACEHOLDER: &str = "Search commits";
pub const HISTORY_LOADING: &str = "Loading commits…";
pub const HISTORY_EMPTY: &str = "No commits yet";
pub const HISTORY_COMPLETE: &str = "All commits loaded";
pub const HISTORY_LIMITED: &str = "Commit limit reached; older history is not shown";
pub const COMMIT_DATE_FORMAT: &str = "%Y-%m-%d %H:%M";

pub fn compare_subject(old: &str, new: &str) -> String {
    format!("{old}..{new}")
}

pub const HISTORY_SEARCH_COMPLETE: &str = "matches in all commits";
pub const HISTORY_SEARCH_PARTIAL: &str = "matches so far, still searching";

pub fn history_search_status(matches: usize, complete: bool) -> String {
    let scope = if complete { HISTORY_SEARCH_COMPLETE } else { HISTORY_SEARCH_PARTIAL };
    format!("{matches} {scope}")
}

pub const GRAPH_COLUMN_MESSAGE: &str = "Message";
pub const GRAPH_COLUMN_AUTHOR: &str = "Author";
pub const GRAPH_COLUMN_SHA: &str = "SHA";
pub const GRAPH_COLUMN_DATE: &str = "Date";
pub const UNCOMMITTED_CHANGES: &str = "Uncommitted changes";

pub fn uncommitted_count(count: usize) -> String {
    format!("{count}")
}

pub fn ref_overflow(count: usize) -> String {
    format!("+{count}")
}
