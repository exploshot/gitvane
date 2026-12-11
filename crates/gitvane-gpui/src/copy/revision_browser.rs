pub const REVISION_BROWSER_ACTION: &str = "Browse files at commit\u{2026}";
pub const REVISION_BROWSER_FIND_PLACEHOLDER: &str = "Filter paths, Enter searches contents";
pub const REVISION_BROWSER_SEARCH: &str = "Search contents";
pub const REVISION_BROWSER_BACK: &str = "Back";
pub const REVISION_BROWSER_CLOSE: &str = "Close";
pub const REVISION_BROWSER_LOADING: &str = "Reading the tree";
pub const REVISION_BROWSER_UNAVAILABLE: &str = "This revision is not available";
pub const REVISION_BROWSER_EMPTY: &str = "No paths match";
pub const REVISION_BROWSER_NO_HITS: &str = "No lines match";
pub const REVISION_BROWSER_SEARCHING: &str = "Searching file contents";
pub const REVISION_BROWSER_FILE_LOADING: &str = "Reading the file";
pub const REVISION_BROWSER_FILE_UNAVAILABLE: &str = "This file is not available at this revision";
pub const REVISION_BROWSER_TRUNCATED: &str = "Results truncated";
pub const REVISION_BROWSER_KEY_HINT: &str = "Esc closes";
pub const JOB_LISTING_TREE: &str = "Listing files";
pub const JOB_GREP_TREE: &str = "Searching file contents";
pub const TREE_LIST_FAILED: &str = "Could not list the files";
pub const GREP_TREE_FAILED: &str = "Could not search the file contents";

pub fn revision_browser_title(short: &str) -> String {
    format!("Files at {short}")
}

pub fn revision_browser_file_title(path: &str, line: Option<usize>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub fn revision_browser_shown(shown: usize, total: usize) -> String {
    format!("Showing {shown} of {total}")
}

pub fn revision_browser_hit(line: usize, text: &str) -> String {
    format!("{line}: {text}")
}
