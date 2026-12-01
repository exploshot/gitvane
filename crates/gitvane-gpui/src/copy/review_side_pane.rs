use crate::model::ReviewThreadState;

pub const REVIEW_SIDE_TAB_THREADS: &str = "Threads";
pub const REVIEW_SIDE_TAB_CHECKS: &str = "Checks";
pub const REVIEW_THREADS_EMPTY: &str = "No one has commented on this pull request yet";
pub const REVIEW_CHECKS_EMPTY: &str = "No checks were reported for this pull request";
pub const REVIEW_CHECKS_UNAVAILABLE: &str = "The provider did not return checks";
pub const REVIEW_THREADS_UNRESOLVED: &str = "Unresolved";
pub const DIFF_THREAD_SHOW_FULL: &str = "Show full thread";
pub const REVIEW_THREADS_RESOLVED: &str = "Resolved";
pub const REVIEW_THREADS_OUTDATED: &str = "Outdated";
pub const REVIEW_THREADS_CONVERSATION: &str = "Pull request comments";
pub const REVIEW_THREAD_GENERAL: &str = "General comment";
pub const DIFF_OUTDATED_THREADS: &str = "Outdated comments";
pub fn thread_state_title(state: ReviewThreadState) -> &'static str {
    match state {
        ReviewThreadState::Unresolved => REVIEW_THREADS_UNRESOLVED,
        ReviewThreadState::Resolved => REVIEW_THREADS_RESOLVED,
        ReviewThreadState::Outdated => REVIEW_THREADS_OUTDATED,
        ReviewThreadState::Conversation => REVIEW_THREADS_CONVERSATION,
    }
}
pub fn diff_thread_replies(count: usize) -> String {
    if count == 1 { "1 reply".to_owned() } else { format!("{count} replies") }
}
pub const DIFF_THREAD_FILE_LEVEL: &str = "File comment";
pub const REVIEW_CHECK_FAILED: &str = "Failed";
pub const REVIEW_CHECK_RUNNING: &str = "Running";
pub const REVIEW_CHECK_PASSED: &str = "Passed";
pub const REVIEW_CHECK_NEUTRAL: &str = "Skipped";
pub const REVIEW_THREAD_REVEAL_FAILED: &str = "Could not show the commented file";
pub const REVIEW_CHECK_OPEN_FAILED: &str = "Could not open the check in the browser";
pub const REVIEW_CHECK_OUTDATED: &str = "Outdated";
pub const REVIEW_SIDE_TAB_ANALYSIS: &str = "Analysis";
pub const REVIEW_ANALYSIS_INTENT: &str = "Intent";
pub const REVIEW_ANALYSIS_GROUPS: &str = "Change groups";
pub const REVIEW_ANALYSIS_EMPTY: &str = "No review analysis is stored for this pull request";
pub const REVIEW_STACK_TITLE: &str = "Stack";
pub const REVIEW_STACK_CURRENT: &str = "This review";
pub const REVIEW_STACK_UNBOUND: &str = "No pull request";
pub const REVIEW_STACK_NAVIGATION_FAILED: &str = "Could not open the neighbouring review";
pub const REVIEW_STACK_NO_NEIGHBOUR: &str = "No further layer of this stack has a pull request";
pub const REVIEW_STACK_ABSENT: &str = "This pull request is not part of a stack";
pub const REVIEW_LINK_REQUIRED: &str = "Link a local repository to see its stack and owners";
pub const REVIEW_STACK_LOAD_FAILED: &str = "Could not read the stacks of the linked repository";
pub const REVIEW_REPOSITORY_LOAD_FAILED: &str = "Could not find the linked local repository";
pub const JOB_RESOLVING_PREVIEW_TAB: &str = "Finding the repository tab";
pub const JOB_LOADING_REVIEW_COMMENTS: &str = "Loading pull request comments";
pub const JOB_LOADING_REVIEW_REPOSITORY: &str = "Finding the linked repository";
pub const JOB_LOADING_REVIEW_STACK: &str = "Loading the review stack";

pub fn review_thread_location(path: &str, line: Option<u64>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub fn diff_thread_range(start: u32, end: u32) -> String {
    format!("Lines {start}-{end}")
}

pub fn diff_outdated_heading(count: usize) -> String {
    format!("{DIFF_OUTDATED_THREADS} ({count})")
}

pub fn review_thread_file_missing(path: &str) -> String {
    format!("{path} is not part of the files changed by this pull request")
}

pub fn review_confidence(percent: u8) -> String {
    format!("Confidence: {percent}%")
}
pub const JOB_LOADING_CHECK_LOG: &str = "Loading the check log";
pub const REVIEW_CHECK_LOG_FAILED: &str = "Could not load the check log";
pub const REVIEW_CHECK_LOG_CLOSE: &str = "Close the check log";
pub const REVIEW_CHECK_LOG_PREVIOUS_ERROR: &str = "Previous error";
pub const REVIEW_CHECK_LOG_NEXT_ERROR: &str = "Next error";
pub const REVIEW_CHECK_LOG_TIMESTAMPS: &str = "Timestamps";
pub const REVIEW_CHECK_LOG_WRAP: &str = "Wrap";
pub const REVIEW_CHECK_LOG_COLLAPSE_ALL: &str = "Collapse all";
pub const REVIEW_CHECK_LOG_EXPAND_ALL: &str = "Expand all";
pub const REVIEW_CHECK_LOG_OUTLINE: &str = "Groups";
pub const REVIEW_CHECK_DURATION_UNAVAILABLE: &str = "Duration unavailable";
pub const REVIEW_CHECK_LOG_NO_ERRORS: &str = "No errors";
pub const REVIEW_CHECK_LOG_SANITISED: &str = "Control characters stripped";
pub fn review_check_log_errors(rank: Option<usize>, total: usize) -> String {
    match rank {
        Some(at) => format!("Error {} of {total}", at + 1),
        None => format!("{total} errors"),
    }
}
pub fn review_check_log_lines(count: usize) -> String {
    format!("{count} lines")
}
pub fn review_check_log_fetched(label: &str) -> String {
    format!("Fetched {label}")
}
pub fn review_check_log_runner(runner: &str) -> String {
    format!("Runner {runner}")
}
pub const REVIEW_CHECK_LOG_TRUNCATED: &str = "The log was cut at the size limit";
pub const REVIEW_CHECK_LOG_EMPTY: &str = "This check produced no log output";
pub const REVIEW_CHECK_LOG_FIND: &str = "Find";
pub const REVIEW_CHECK_LOG_FIND_PLACEHOLDER: &str = "Find in log";
pub const REVIEW_CHECK_LOG_PENDING: &str = "The log is not available yet; checking again";
pub const REVIEW_CHECK_INVALID: &str = "The selected check is no longer listed";
pub const REVIEW_SUGGESTION_LABEL: &str = "Suggested change";
pub const REVIEW_SUGGESTION_REMOVES_LINES: &str = "Removes the selected lines";
