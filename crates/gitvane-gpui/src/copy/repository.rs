pub const SIDEBAR_COLLAPSE: &str = "«";
pub const SIDEBAR_EXPAND: &str = "»";
pub const REF_COMMIT_NOT_LOADED: &str = "The commit of this ref is not in the loaded history";
pub const SECTION_BRANCHES: &str = "Branches";
pub const SECTION_REMOTES: &str = "Remotes";
pub const SECTION_TAGS: &str = "Tags";
pub const TAGS_UNAVAILABLE: &str = "Tags unavailable";
pub const TAGS_LOAD_FAILED: &str = "Could not read the repository tags";
pub const SECTION_STASHES: &str = "Stashes";
pub const SECTION_WORKTREES: &str = "Worktrees";
pub const SECTION_SUBMODULES: &str = "Submodules";
pub const SECTION_SUBTREES: &str = "Subtrees";
pub const WORKTREE_MISSING: &str = "missing";
pub const SIDEBAR_FILTER_PLACEHOLDER: &str = "Filter refs";
pub const SIDEBAR_EMPTY: &str = "No matching refs";
pub const SIDEBAR_EMPTY_DETAIL: &str =
    "Clear the filter to see every branch, tag, stash, worktree, submodule and subtree.";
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

pub const REPOSITORY_PATH_UNNAMED: &str = "The repository path has no directory name";

pub fn ref_overflow(count: usize) -> String {
    format!("+{count}")
}
pub const REPOSITORY_REFRESH: &str = "Refresh";
pub const REPOSITORY_SETTINGS: &str = "Settings";
pub const REMOTE_HOST_LABEL_FAILED: &str = "Could not read the remote repository host";
pub const DETAIL_SEPARATOR: &str = " \u{b7} ";

pub fn remote_host(host: &str, port: Option<u16>, path: &str) -> String {
    match port {
        Some(port) => format!("{host}:{port}{DETAIL_SEPARATOR}{path}"),
        None => format!("{host}{DETAIL_SEPARATOR}{path}"),
    }
}
