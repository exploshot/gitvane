pub const REVIEW_SIDE_TAB_THREADS: &str = "Threads";
pub const REVIEW_SIDE_TAB_CHECKS: &str = "Checks";
pub const REVIEW_THREADS_EMPTY: &str = "No one has commented on this pull request yet";
pub const REVIEW_THREADS_UNAVAILABLE: &str = "The provider did not return comments";
pub const REVIEW_CHECKS_EMPTY: &str = "No checks were reported for this pull request";
pub const REVIEW_CHECKS_UNAVAILABLE: &str = "The provider did not return checks";
pub const REVIEW_THREADS_UNRESOLVED: &str = "Unresolved";
pub const REVIEW_THREADS_RESOLVED: &str = "Resolved";
pub const REVIEW_THREADS_OUTDATED: &str = "Outdated";
pub const REVIEW_THREAD_GENERAL: &str = "General comment";
pub const REVIEW_CHECK_FAILED: &str = "Failed";
pub const REVIEW_CHECK_RUNNING: &str = "Running";
pub const REVIEW_CHECK_PASSED: &str = "Passed";
pub const REVIEW_CHECK_NEUTRAL: &str = "Skipped";
pub const REVIEW_THREAD_REVEAL_FAILED: &str = "Could not show the commented file";
pub const REVIEW_CHECK_OPEN_FAILED: &str = "Could not open the check in the browser";

pub fn review_thread_location(path: &str, line: Option<u64>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub fn review_thread_file_missing(path: &str) -> String {
    format!("{path} is not part of the files changed by this pull request")
}

pub fn review_thread_hidden_replies(count: usize) -> String {
    format!("{count} more in this thread")
}
