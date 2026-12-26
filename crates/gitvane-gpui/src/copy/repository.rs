use super::{DETACHED_HEAD, plural};
use shared_types::text_safety::escape_control;

pub const HISTORY_SCOPE_DETACHED: &str = "History list is unavailable";
pub const SIDEBAR_COLLAPSE: &str = "Collapse Explorer";
pub const SIDEBAR_EXPAND: &str = "Expand Explorer";
pub const SIDEBAR_NEW_BRANCH: &str = "New branch";
pub const SIDEBAR_MORE_ACTIONS: &str = "More repository actions";
pub const SIDEBAR_REMOTE_ACTIONS: &str = "Remote actions";
pub const SIDEBAR_REVEAL_HEAD: &str = "Scroll the graph to HEAD";
pub const SECTION_ACTION_WORKTREES: &str = "Manage worktrees";
pub const SECTION_ACTION_SUBMODULES: &str = "Refresh submodules";
pub const ACTION_STASH_CHANGES: &str = "Stash changes";
pub const ACTION_ADD_SUBTREE: &str = "Add subtree";

pub fn sidebar_fetch_remote(remote: &str) -> String {
    format!("Fetch {remote}")
}
pub const SIDEBAR_HEAD_CLEAN: &str = "Clean";

pub fn open_preview_summary(branch: Option<&str>, dirty_files: usize) -> String {
    let branch = match branch {
        Some(branch) => branch,
        None => DETACHED_HEAD,
    };
    let status = if dirty_files == 0 {
        SIDEBAR_HEAD_CLEAN.to_owned()
    } else {
        plural(dirty_files, "changed file", "changed files")
    };
    format!("{branch}{DETAIL_SEPARATOR}{status}")
}

pub const OPEN_SUMMARY_SAVE_FAILED: &str = "Could not save the repository summary";
pub const SIDEBAR_COUNT_UNKNOWN: &str = "—";
pub const SECTION_COUNT_UNAVAILABLE: &str = "?";
pub const SECTION_COUNT_LOADING: &str = "…";
pub const BRANCH_NO_UPSTREAM: &str = "No upstream configured";
pub const UPSTREAM_GONE: &str = "upstream not on the remote";

pub fn upstream_gone(upstream: &str) -> String {
    format!("{upstream} (not on the remote)")
}
pub const SECTION_REMOTE_HOST: &str = "Remote host";
pub const HOST_SPECS_UNKNOWN: &str = "Host specs not requested yet";
pub const HOST_SPECS_UNAVAILABLE: &str = "Host specs unavailable";
pub const HOST_SPECS_LOAD_FAILED: &str = "Could not read the remote host specs";
pub const HOST_UNAVAILABLE: &str = "Remote host unavailable";
pub const HOST_SUMMARY_FAILED: &str = "Could not read the remote host details";
pub const JOB_LOADING_HOST_SPECS: &str = "Loading remote host specs";
const BYTES_PER_GIBIBYTE: f64 = (1u64 << 30) as f64;

pub fn host_daemon(version: &str) -> String {
    format!("Daemon {version}")
}

pub fn host_repositories(count: usize) -> String {
    super::plural(count, "repository open", "repositories open")
}

pub fn host_specs(cpu_count: u32, memory_bytes: u64, kernel: &str) -> String {
    let cores = plural(cpu_count, "core", "cores");
    let memory = memory_bytes as f64 / BYTES_PER_GIBIBYTE;
    format!("{cores}{DETAIL_SEPARATOR}{memory:.1} GiB{DETAIL_SEPARATOR}{kernel}")
}
pub const SECTION_BRANCHES: &str = "Local";
pub const SECTION_REMOTES: &str = "Remotes";
pub const SECTION_TAGS: &str = "Tags";
pub const TAGS_LOAD_FAILED: &str = "Could not read the repository tags";
pub const WORKTREES_UNAVAILABLE: &str = "Worktrees unavailable";
pub const WORKTREES_LOAD_FAILED: &str = "Could not read the repository worktrees";
pub const SUBMODULES_LOAD_FAILED: &str = "Could not read the repository submodules";
pub const SUBTREES_LOAD_FAILED: &str = "Could not read the repository subtrees";
pub const SECTION_STASHES: &str = "Stashes";
pub const SECTION_WORKTREES: &str = "Worktrees";
pub const SECTION_SUBMODULES: &str = "Submodules";
pub const SECTION_SUBTREES: &str = "Subtrees";
pub const SECTION_PULL_REQUESTS: &str = "Pull requests";
pub const SIDEBAR_FILTER_PLACEHOLDER: &str = "Filter or contains:SHA";
pub const BRANCH_CONTAINS_FAILED: &str = "Could not list the branches containing the commit";
pub const JOB_BRANCH_CONTAINS: &str = "Finding branches containing the commit";
pub const SIDEBAR_EMPTY: &str = "No matching entries";
pub const SIDEBAR_EMPTY_DETAIL: &str =
    "Clear the filter to see every branch, tag, stash, worktree, submodule and subtree.";
pub const OPERATION_MERGE: &str = "Merge in progress";
pub const OPERATION_REBASE: &str = "Rebase in progress";
pub const OPERATION_CHERRY_PICK: &str = "Cherry-pick in progress";
pub const OPERATION_REVERT: &str = "Revert in progress";

pub fn operation_job_label(operation: &str, repository: &str) -> String {
    format!("{operation} · {repository}")
}

pub fn back_to_parent(label: &str) -> String {
    format!("Back to {label}")
}
pub const REPOSITORY_LOCATE: &str = "Locate repository";
pub const JOB_LOADING_REPOSITORY: &str = "Loading repository";
pub const JOB_INDEXING_CODE: &str = "Indexing code for search";
pub const CODE_INDEX_FAILED: &str = "The code index could not be updated";
pub const CODE_INDEX_FULL: &str = "The code index reached its size limit";
pub const JOB_LOADING_LISTINGS: &str = "Loading tags, worktrees and submodules";
pub const LISTINGS_LOAD_FAILED: &str = "Could not load tags, worktrees and submodules";
pub const JOB_LOADING_SUBTREES: &str = "Loading subtrees";
pub const JOB_COUNTING_DIVERGENCE: &str = "Counting branch divergence";
pub const DIVERGENCE_LOAD_FAILED: &str = "Could not count branch divergence";
pub const JOB_LOADING_REMOTES: &str = "Loading remotes";
pub const REMOTES_LOAD_FAILED: &str = "Could not load the remotes";
pub const REPOSITORY_LOAD_FAILED: &str = "Could not load the repository";
pub const REPOSITORY_WATCH_FAILED: &str = "Repository changes are no longer tracked";
pub const REPOSITORY_UNAVAILABLE: &str = "Repository unavailable";
pub const JOB_LOADING_HISTORY: &str = "Loading commit history";
pub const JOB_CHECKING_SELECTION: &str = "Checking the selected commits";
pub const HISTORY_LOAD_FAILED: &str = "Could not load the commit history";
pub const STASH_PART_TRACKED: &str = "Tracked files";
pub const STASH_PART_UNTRACKED: &str = "Untracked files";
pub const STASH_COPY_PATCH: &str = "Copy patch";
pub const STASH_ASK_DROP: &str = "Drop\u{2026}";
pub const STASH_CONFIRM_DROP: &str = "Drop stash";
pub const STASH_BASE_LABEL: &str = "Based on";
pub const STASH_SHOW_BASE: &str = "Show base in history";
pub fn stash_ref(index: usize) -> String {
    format!("stash@{{{index}}}")
}
pub fn stash_drop_question(reference: &str) -> String {
    format!("Drop {reference}?")
}
pub const HISTORY_ACTIONS: &str = "History actions";
pub const COMPARE_ACTION: &str = "Compare";
pub const COMPARE_FORM_ACTION: &str = "Compare revisions…";
pub const COMPARE_LOAD: &str = "Load";
pub const COMPARE_CLOSE: &str = "Close comparison form";
pub const COMPARE_PICK_REF: &str = "References";
pub const COMPARE_OLD_REF_TITLE: &str = "Old reference";
pub const COMPARE_NEW_REF_TITLE: &str = "New reference";
pub const COMPARE_OLD_PLACEHOLDER: &str = "Old SHA or ref";
pub const COMPARE_NEW_PLACEHOLDER: &str = "New SHA or ref";
pub const COMPARE_PATH_PLACEHOLDER: &str = "Limit to path (optional)";
pub const HISTORY_FIND_PLACEHOLDER: &str = "Find commits by message, author or SHA";
pub const CODE_SEARCH_PLACEHOLDER: &str = "Search added or removed code, or list a range A..B";
pub const COMMIT_FILTER_SCOPE: &str = "Filter";
pub const FILTER_SEARCH_PLACEHOLDER: &str = "author: since: until: path:";
pub const FILTER_ALL_BRANCHES: &str = "All branches";
pub const FILTER_NEEDS_PREFIX: &str = "Start with author:, since:, until: or path:";
pub const FIND_PREVIOUS: &str = "Previous match";
pub const FIND_NEXT: &str = "Next match";
pub const FIND_CLOSE: &str = "Clear find";

pub fn find_counter(position: Option<usize>, total: usize) -> String {
    match position {
        Some(at) => format!("{} of {total}", at + 1),
        None => plural(total, "result", "results"),
    }
}
pub const HISTORY_EMPTY: &str = "No commits yet";

pub fn unborn_branch_label(branch: &str) -> String {
    format!("{branch} ({HISTORY_EMPTY})")
}
pub const HISTORY_SEARCH_LOADED_ONLY: &str =
    "Searches the loaded history. Commits outside this history are not included.";
pub const WORKTREE_PATH_UNAVAILABLE: &str = "The worktree is no longer listed";
pub const SUBMODULE_PATH_UNAVAILABLE: &str = "The submodule is no longer listed";
pub const REF_TARGET_UNAVAILABLE: &str = "The ref has no commit to show in history";
pub const COMMIT_UNREACHABLE: &str = "The commit is not reachable from any ref";
pub const JOB_REVEALING_COMMIT: &str = "Locating commit in history";
pub const COMMIT_DATE_FORMAT: &str = "%Y-%m-%d %H:%M";

pub const REPOSITORY_PATH_UNNAMED: &str = "The repository path has no directory name";

const COMPARE_PATH_SEPARATOR: &str = " -- ";

pub fn compare_subject(old: &str, new: &str, path: Option<&str>) -> String {
    match path {
        Some(path) => format!("{old}..{new}{COMPARE_PATH_SEPARATOR}{path}"),
        None => format!("{old}..{new}"),
    }
}

pub const COMPARE_OLD_IS_ANCESTOR: &str = "first is an ancestor of second";
pub const COMPARE_SINCE_SPLIT: &str = "Changes since they split";
pub const COMPARE_DIRECT: &str = "Difference between the two";
pub const COMPARE_UNRELATED: &str = "No shared history: difference between the two";
pub const COMPARE_ANCESTRY_FAILED: &str =
    "Could not determine whether the first revision is an ancestor";
pub const SEARCH_FIELD_CLEAR: &str = "Clear";
pub const COMMIT_SEARCH_SCOPE: &str = "Commits";
pub const CODE_SEARCH_SCOPE: &str = "Code changes";
pub const CODE_SEARCH_EMPTY: &str = "No matching commits";
pub const CODE_SEARCH_FOUND: &str = "Matching commits";
pub const CODE_SEARCH_TRUNCATED: &str = "Search stopped at its commit or result bound";
pub const CODE_SEARCH_UNSEARCHED: &str = "Not every commit was searched";
pub fn code_search_unsearched(commits: u32) -> String {
    format!(
        "Commits not searched, their contents are not cloned: {commits}. Fetching reads the files \
         of up to {} commits",
        git_engine::MAX_HISTORY_SEARCH_COMMITS
    )
}
pub const CODE_SEARCH_TRUNCATED_UNSEARCHED: &str =
    "Search stopped at its commit or result bound; not every commit was searched";
pub const CODE_SEARCH_TOO_LONG: &str = "Search text is too long";
pub const CODE_SEARCH_FAILED: &str = "Code history search is unavailable";
pub const JOB_CODE_SEARCH: &str = "Searching code history";
pub const CODE_SEARCH_FILES_SCOPE: &str = "Current files (last commit)";
pub const CODE_SEARCH_FILES_PLACEHOLDER: &str = "Search the code of the last commit";
pub const CODE_SEARCH_NO_LINES: &str = "No matches in the last commit";
pub const CODE_SEARCH_INCOMPLETE: &str =
    "The code index is not complete yet; showing what is found so far";
pub const CODE_SEARCH_FILES_TRUNCATED: &str = "Showing the best matches only";
pub const CODE_SEARCH_FILES_FAILED: &str = "Code search is unavailable";
pub const JOB_FILE_SEARCH: &str = "Searching current files";
pub const GRAPH_COLUMN_REFS: &str = "Branch / tag";
pub const GRAPH_COLUMN_GRAPH: &str = "Graph";
pub const GRAPH_COLUMN_MESSAGE: &str = "Commit message";
pub const GRAPH_COLUMN_AUTHOR: &str = "Author";
pub const GRAPH_COLUMN_WHEN: &str = "When";
pub const GRAPH_COLUMN_SHA: &str = "SHA";
pub const RELATIVE_NOW: &str = "now";

pub fn relative_elapsed(amount: i64, suffix: &str) -> String {
    format!("{amount}{suffix} ago")
}
pub const GRAPH_WIP_LABEL: &str = "WIP";
pub const GRAPH_WIP_CURRENT: &str = "Current workspace";
pub const GRAPH_WIP_CONFLICTED: &str = "!";
pub const GRAPH_WIP_MODIFIED: &str = "M";
pub const GRAPH_WIP_ADDED: &str = "+";
pub const GRAPH_WIP_DELETED: &str = "\u{2212}";
pub const GRAPH_WIP_OPEN_WORKTREE: &str = "Open Worktree";
pub const GRAPH_WIP_CONFLICTED_NOUN: &str = "conflicted file";
pub const GRAPH_WIP_MODIFIED_NOUN: &str = "modified file";
pub const GRAPH_WIP_ADDED_NOUN: &str = "added file";
pub const GRAPH_WIP_DELETED_NOUN: &str = "deleted file";
const GRAPH_WIP_PLURAL_SUFFIX: &str = "s";
pub fn graph_wip_tooltip(count: usize, noun: &str) -> String {
    let suffix = if count == 1 { "" } else { GRAPH_WIP_PLURAL_SUFFIX };
    format!("{count} {noun}{suffix}")
}
pub fn worktree_tooltip(path: &str, reason: &str) -> String {
    format!("{path}\n{reason}")
}
pub fn worktree_name_branch(name: &str, branch: &str) -> String {
    format!("{name}{DETAIL_SEPARATOR}{branch}")
}
pub const WORKTREE_ROW_UNAVAILABLE: &str = "Unavailable";
pub const WORKTREE_OVERLAP_HINT_PREFIX: &str = "Also uncommitted in";
pub fn worktree_overlap_partner_line(
    partner: &str,
    files: &[String],
    hidden_files: usize,
) -> String {
    let mut shown = files.join(", ");
    if hidden_files > 0 {
        shown.push_str(&format!(" (+{hidden_files} more)"));
    }
    format!("{WORKTREE_OVERLAP_HINT_PREFIX} {partner}: {shown}")
}
pub fn worktree_overlap_hint(lines: &[String], hidden_partners: usize) -> String {
    let mut text = lines.join("\n");
    if hidden_partners > 0 {
        text.push_str(&format!("\n+{hidden_partners} more"));
    }
    text
}
pub fn graph_wip_count(symbol: &str, count: usize) -> String {
    format!("{symbol} {count}")
}

pub const REF_LABEL_ELLIPSIS: &str = "\u{2026}";
pub const GRAPH_REF_MENU_CURRENT: &str = "Current";
pub const GRAPH_REF_MENU_READ_ONLY: &str = "No checkout from here";
pub const GRAPH_REF_KIND_LOCAL: &str = "Local branch";
pub const GRAPH_REF_KIND_REMOTE: &str = "Remote branch";
pub const GRAPH_REF_KIND_TAG: &str = "Tag";
pub const GRAPH_REF_MENU_SWITCH: &str = "Switch branch";
pub const GRAPH_REF_MENU_OPEN_WORKTREE: &str = "Open worktree";
pub const GRAPH_REF_MENU_BUSY: &str = "Wait for the current repository operation to finish.";

pub fn graph_ref_worktree(path: &str) -> String {
    format!("Checked out in {path}")
}

pub fn graph_unlinked_worktrees(paths: &[String]) -> String {
    format!("Also checked out in {}", paths.join(", "))
}

pub fn head_ref(name: &str) -> String {
    format!("HEAD \u{2192} {name}")
}

pub fn ref_overflow(count: usize) -> String {
    format!("+{count}")
}
pub const REPOSITORY_REFRESH: &str = "Refresh";
pub const REPOSITORY_SETTINGS: &str = "Settings";
pub const DETAIL_SEPARATOR: &str = " \u{b7} ";

pub fn commit_count(count: u32) -> String {
    super::plural(count, "commit", "commits")
}

#[derive(Debug, Clone, Copy)]
pub enum BranchLink<'a> {
    Untracked,
    Upstream(&'a str),
    TrackedBy(&'a str),
}

pub const BRANCH_TIP_UPSTREAM: &str = "Upstream";
pub const BRANCH_TIP_TRACKED_BY: &str = "Tracked by";
pub const BRANCH_TIP_AHEAD: &str = "Ahead";
pub const BRANCH_TIP_BEHIND: &str = "Behind";
pub const BRANCH_CARD_UNTRACKED: &str = "Not tracking a remote branch";
pub const BRANCH_CARD_TIP: &str = "Tip commit";

pub fn branch_card_relation(local: &str, upstream: &str, ahead: u32, behind: u32) -> String {
    match (ahead, behind) {
        (0, 0) => format!("{local} is up to date with {upstream}"),
        (ahead, 0) => format!("{local} is {ahead} ahead of {upstream}"),
        (0, behind) => format!("{local} is {behind} behind {upstream}"),
        (ahead, behind) => format!("{local} is {ahead} ahead and {behind} behind {upstream}"),
    }
}

pub const REPOSITORY_SEARCH_PLACEHOLDER: &str = "Search recent repositories…";
pub const BRANCH_SEARCH_PLACEHOLDER: &str = "Search local branches…";
pub const REMOTES_SEARCH_PLACEHOLDER: &str = "Search remotes…";
pub const BRANCH_SWITCHER_SWITCHING: &str = "Switching branch…";
pub const JOB_GRAPH_INSIGHTS: &str = "Loading history insights";
pub const GRAPH_INSIGHTS_SHOW: &str = "Show history insights";
pub const GRAPH_INSIGHTS_HIDE: &str = "Hide history insights";
pub const GRAPH_INSIGHTS_TITLE: &str = "Commit dates";
pub const JOB_GRAPH_HEAT: &str = "Loading commit heat";
pub const GRAPH_HEAT_LOAD_FAILED: &str = "Commit heat could not be loaded";
pub const GRAPH_HEAT_OVERLAY: &str = "Commit heat";
pub const GRAPH_HEAT_OFF: &str = "Off";
pub const GRAPH_HEAT_CHURN: &str = "Churn";
pub const GRAPH_HEAT_FILES_CHANGED: &str = "Files changed";
pub const GRAPH_INSIGHTS_CLEAR: &str = "Clear";
pub const GRAPH_INSIGHTS_NONE: &str = "No commits in this date range";
pub const GRAPH_INSIGHTS_RANGE_INVALID: &str = "The selected date range is not valid";

pub const TRUST_FOLDER_TITLE: &str = "Trust this folder?";
pub const TRUST_FOLDER_WARNING: &str = "Git settings and hooks in a folder can run programs as you. \
     Trust it only if you know who put it there. This adds the folder to safe.directory in your \
     Git settings.";
pub const TRUST_FOLDER_CONFIRM: &str = "Trust this folder";
pub const TRUST_FOLDER_FAILED: &str = "The folder could not be trusted";

pub fn trust_folder_subject(
    folder: &std::path::Path,
    refused: &std::path::Path,
    owner: &str,
) -> String {
    let shown = |path: &std::path::Path| escape_control(&path.to_string_lossy());
    if folder == refused {
        format!("{} belongs to {owner}.", shown(folder))
    } else {
        format!("{} belongs to {owner}. Trusting allows {}.", shown(refused), shown(folder))
    }
}
