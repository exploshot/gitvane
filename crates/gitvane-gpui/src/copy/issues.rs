pub const ISSUES_TITLE: &str = "Issues";
pub const ISSUES_LOADING: &str = "Loading issues";
pub const ISSUES_NO_CONNECTION: &str = "No issue tracker connected; connect one in Settings";
pub const ISSUES_NO_RESULTS: &str = "No issues match the filters";
pub const ISSUES_LINK_HINT: &str =
    "Not linked to a tracker: enter the issue key prefix, then link a connection";
pub const ISSUES_PLACEHOLDER: &str = "Search issues";
pub const ISSUES_PREFIX_PLACEHOLDER: &str = "Issue key prefix, for example NGG";
pub const ISSUES_REFRESH: &str = "Refresh";
pub const ISSUES_LOAD_MORE: &str = "Load more tracker issues";
pub const ISSUES_STALE: &str = "Showing cached issues; the tracker could not be reached";
pub const ISSUE_OPEN: &str = "Open";
pub const ISSUE_START_WORK: &str = "Start work";
pub const ISSUE_LINK: &str = "Link";
pub const ISSUE_DETAIL_SEPARATOR: &str = " \u{b7} ";
pub const ISSUE_NO_STATE: &str = "state unavailable";
pub const ISSUE_UNASSIGNED: &str = "unassigned";

pub const ISSUES_FILTER_ALL: &str = "All states";
pub const ISSUES_FILTER_OPEN: &str = "Open";
pub const ISSUES_FILTER_IN_PROGRESS: &str = "In progress";
pub const ISSUES_FILTER_CLOSED: &str = "Closed";
pub const ISSUES_SORT_UPDATED: &str = "Sort: updated";
pub const ISSUES_SORT_TITLE: &str = "Sort: title";
pub const ISSUES_SORT_LABEL: &str = "Sort: id";

pub const JOB_LOADING_ISSUES: &str = "Loading issues";
pub const JOB_OPENING_ISSUE: &str = "Opening issue";
pub const JOB_LINKING_ISSUES: &str = "Linking issue tracker";
pub const JOB_STARTING_ISSUE_WORK: &str = "Creating issue branch";
pub const ISSUES_LOAD_FAILED: &str = "Could not load tracker issues";
pub const ISSUE_OPEN_FAILED: &str = "Could not open the issue";
pub const ISSUES_LINK_FAILED: &str = "Could not link the issue tracker";
pub const ISSUE_BRANCH_FAILED: &str = "Could not create the issue branch";
pub const ISSUE_BRANCH_CREATED: &str = "Issue branch created.";
pub const ISSUES_LINKED: &str = "Issue tracker linked.";
pub const ISSUES_LIST_FAILURE: &str = "Some issues could not be listed";
pub const ISSUES_FAILURE_SEPARATOR: &str = "; ";
pub const ISSUES_FAILURE_SIGN_IN: &str = "Sign in to the tracker";
pub const ISSUES_FAILURE_PERMISSION: &str = "The tracker denied access";
pub const ISSUES_FAILURE_NETWORK: &str = "The tracker could not be reached";
pub const ISSUES_FAILURE_INVALID_RESPONSE: &str = "The tracker sent an unreadable response";
pub const ISSUES_FAILURE_CONNECTION: &str = "The tracker connection is unavailable";

pub fn issues_failure_rate_limited(seconds: u64) -> String {
    format!("The tracker rate limited the request; retry in {seconds} s")
}

pub fn issues_failure_field(path: &str) -> String {
    format!("The tracker sent an unreadable response in {path}")
}
