pub const MULTIPLAN_TAB: &str = "Multiplan";
pub const MULTIPLAN_LOADING: &str = "Loading multiplans…";
pub const JOB_LOADING_MULTIPLANS: &str = "Loading multiplans";
pub const JOB_LOADING_MULTIPLAN: &str = "Loading multiplan";
pub const MULTIPLAN_LIST_FAILED: &str = "Could not load multiplans";
pub const MULTIPLAN_LOAD_FAILED: &str = "Could not load the multiplan";
pub const MULTIPLAN_MISSING_PR: &str = "Multiplan PR unavailable";
pub const MULTIPLAN_MISSING_GROUP: &str = "Multiplan group unavailable";
pub const MULTIPLAN_EMPTY: &str = "No multiplans";
pub const MULTIPLAN_BOARD: &str = "Look at next";
pub const MULTIPLAN_NEXT: &str = "Do next";
pub const MULTIPLAN_NO_PRS: &str = "No active PRs";
pub const MULTIPLAN_NO_RANKED: &str = "No next PRs";
pub const MULTIPLAN_MINUTES_UNKNOWN: &str = "Minutes unknown";
pub const MULTIPLAN_GUIDE_SHOW: &str = "How multiplans work";
pub const MULTIPLAN_GUIDE_HIDE: &str = "Hide guidance";
pub const MULTIPLAN_GUIDE_TITLE: &str = "How multiplans work";
pub const MULTIPLAN_GUIDE_STEPS: [(&str, &str); 4] = [
    (
        "Add PRs",
        "Open the Multiplan tab and use Not in this multiplan to add open PRs from your connected repositories.",
    ),
    (
        "Set dependencies",
        "Open the Dependencies tab to see which PRs block others. Resolve any blocking cycle before approving.",
    ),
    (
        "Approve",
        "Select a PR, answer its open questions, then use Multiplan approval to approve the plan and verification checks. A changed PR needs a new approval.",
    ),
    (
        "Build window",
        "Approved PRs build only inside the build window. Set its time zone, hours and days in the header; outside it, approved PRs wait as ready to build.",
    ),
];

pub const MULTIPLAN_BUCKET_NEEDS_ANSWER: &str = "Answer a question";
pub const MULTIPLAN_BUCKET_NEEDS_APPROVAL: &str = "Approve to build";
pub const MULTIPLAN_BUCKET_READY: &str = "Ready to build";
pub const MULTIPLAN_BUCKET_WAITING: &str = "Waits on open PRs";
pub const MULTIPLAN_BUCKET_IN_PROGRESS: &str = "Running now";

pub const MULTIPLAN_STATUS_NOT_STARTED: &str = "Not started";
pub const MULTIPLAN_STATUS_WAITS_YOU: &str = "Needs your answer";
pub const MULTIPLAN_STATUS_NEEDS_FIX: &str = "Needs fix";
pub const MULTIPLAN_STATUS_READY_MERGE: &str = "Ready to merge";
pub const MULTIPLAN_STATUS_IN_PROGRESS: &str = "In progress";
pub const MULTIPLAN_STATUS_MERGED: &str = "Merged";

pub const MULTIPLAN_CI_GREEN: &str = "CI green";
pub const MULTIPLAN_CI_RED: &str = "CI red";
pub const MULTIPLAN_CI_RUNNING: &str = "CI running";
pub const MULTIPLAN_CI_FLAKY: &str = "CI flaky";
pub const MULTIPLAN_CI_UNKNOWN: &str = "CI unknown";

pub const MULTIPLAN_SIZE_S: &str = "Size S";
pub const MULTIPLAN_SIZE_M: &str = "Size M";
pub const MULTIPLAN_SIZE_L: &str = "Size L";
pub const MULTIPLAN_READ_UNREAD: &str = "Unread";
pub const MULTIPLAN_READ_READ: &str = "Read";
pub const MULTIPLAN_READ_CHANGED: &str = "Changed";

pub fn multiplan_totals(prs: usize, repositories: usize, approved: usize) -> String {
    format!("{prs} PRs · {repositories} repositories · {approved} approved")
}

pub fn multiplan_open_questions(count: usize) -> String {
    format!("{count} open questions")
}

pub fn multiplan_builds(start: &str) -> String {
    format!("Builds tonight {start}")
}

pub fn multiplan_unblocks(count: usize) -> String {
    format!("Unblocks {count}")
}

pub fn multiplan_extra_keys(count: usize) -> String {
    format!("+{count}")
}

pub fn multiplan_eligible(count: usize) -> String {
    format!("{count} eligible")
}

pub fn multiplan_minutes(minutes: i64) -> String {
    format!("{minutes} min")
}

pub fn multiplan_context(cost: u8) -> String {
    format!("Context {cost}")
}

pub fn multiplan_rank(rank: usize, bucket: &str) -> String {
    format!("#{rank} {bucket}")
}
