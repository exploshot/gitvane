use shared_types::jira_outbox::JiraEntryError;

pub const ISSUES_TITLE: &str = "Issues";
pub const ISSUES_NO_CONNECTION: &str = "No issue tracker connected";
pub const ISSUES_CONNECT: &str = "Connect";
pub const ISSUES_NO_RESULTS: &str = "No issues match the filters";
pub const ISSUES_NO_ISSUES: &str = "No issues in this repository";
pub const ISSUES_NO_ISSUES_DETAIL: &str = "No issues were returned for this repository.";

pub fn issues_shown(total: usize) -> String {
    format!("{total} shown")
}

pub fn issues_filtered_detail(total: usize) -> String {
    format!(
        "{} by the state, scope or source filter or the search.",
        super::plural(total, "loaded issue is hidden", "loaded issues are hidden")
    )
}
pub const ISSUES_LINK_HINT: &str =
    "Not linked to a tracker: enter the issue key prefix, then link a connection";
pub const ISSUES_PLACEHOLDER: &str = "Search loaded issues";
pub const ISSUES_PREFIX_PLACEHOLDER: &str = "Issue key prefix, for example PROJ";
pub const ISSUES_STALE: &str = "Showing cached issues; the tracker could not be reached";
pub const ISSUE_OPEN: &str = "Open";
pub const ISSUE_START_WORK: &str = "Start work";
pub const ISSUE_LINK: &str = "Link";
pub const ISSUE_NO_STATE: &str = "state unavailable";
pub const ISSUE_NO_UPDATED: &str = "\u{2014}";
pub const ISSUE_UNASSIGNED: &str = "unassigned";
pub const ISSUE_COMMENT_NO_AUTHOR: &str = "no author";

pub const ISSUES_SCOPE_OPEN: &str = "All open";
pub const ISSUES_SCOPE_ASSIGNED: &str = "Assigned to me";
pub const ISSUES_SCOPE_MENTIONED: &str = "Mentioned";
pub const ISSUES_FILTER_OPEN: &str = "Open";
pub const ISSUES_FILTER_IN_PROGRESS: &str = "In progress";
pub const ISSUES_FILTER_CLOSED: &str = "Closed";
pub const ISSUES_SCOPE_HEADING: &str = "Show";
pub const ISSUES_SOURCE_HEADING: &str = "Source";
pub const ISSUES_SORT_HEADING: &str = "Sort";
pub const ISSUES_SORT_UPDATED: &str = "Updated";
pub const ISSUES_SORT_TITLE: &str = "Title";
pub const ISSUES_SORT_LABEL: &str = "Id";

pub const JOB_LOADING_ISSUES: &str = "Loading issues";
pub const JOB_OPENING_ISSUE: &str = "Opening issue";
pub const JOB_LOADING_PROVIDER_ISSUES: &str = "Loading provider issues";
pub const JOB_LOADING_PROVIDER_ISSUE_DETAIL: &str = "Loading provider issue details";
pub const ISSUES_PROVIDER_DETAIL_FAILED: &str = "Could not load the provider issue details";
pub const JOB_OPENING_PROVIDER_ISSUE: &str = "Opening provider issue";
pub const JOB_LINKING_ISSUES: &str = "Linking issue tracker";
pub const JOB_STARTING_ISSUE_WORK: &str = "Creating issue branch";
pub const ISSUES_LOAD_FAILED: &str = "Could not load tracker issues";
pub const ISSUE_OPEN_FAILED: &str = "Could not open the issue";
pub const ATTACHMENT_OPEN_FAILED: &str = "Could not open the attachment";
pub const ISSUES_PROVIDER_LOAD_FAILED: &str = "Could not load provider issues";
pub const ISSUES_UNAVAILABLE: &str = "Issues are unavailable";
pub const ISSUES_PROVIDER_CURSOR_REPEATED: &str =
    "The provider repeated a page cursor; some issues could not be loaded";
pub const ISSUE_PROVIDER_URL_REFUSED: &str = "The provider returned an unsafe issue address";
pub const ISSUES_LINK_FAILED: &str = "Could not link the issue tracker";
pub const ISSUE_BRANCH_FAILED: &str = "Could not create the issue branch";
pub const ISSUE_BRANCH_CREATED: &str = "Issue branch created.";
pub const ISSUE_BRANCH_SWITCH: &str = "Switch to it";
pub const ISSUE_BRANCH_TITLE: &str = "Create issue branch";
pub const ISSUE_BRANCH_WARNING: &str = "The new branch holds what its base holds now.";
pub const ISSUE_BRANCH_FROM_DEFAULT: &str = "Create from default branch";
pub const ISSUE_BRANCH_FROM_CURRENT: &str = "Create from current checkout";
const ISSUE_BRANCH_DETACHED: &str = "a detached commit";

pub fn issue_branch_base(branch: &str, trunk: Option<&str>, current: Option<&str>) -> String {
    let current = match current {
        Some(current) => current,
        None => ISSUE_BRANCH_DETACHED,
    };
    match trunk {
        Some(trunk) => format!(
            "{branch} from local {trunk} (default), which may be behind the remote. Checked out: \
             {current}."
        ),
        None => format!("{branch} from {current}, the current checkout."),
    }
}

pub fn issue_branch_created(branch: &str, repository: &str) -> String {
    format!("Branch {branch} created in {repository}.")
}
pub const ISSUES_LINKED: &str = "Issue tracker linked.";
pub const ISSUES_LIST_FAILURE: &str = "Some issues could not be listed";
pub const ISSUES_FAILURE_UNKNOWN_SOURCE: &str = "An unknown tracker connection";
pub const ISSUES_FAILURE_SEPARATOR: &str = "; ";
pub const ISSUES_FAILURE_SIGN_IN: &str = "Sign in to the tracker";
pub const ISSUES_FAILURE_PERMISSION: &str = "The tracker denied access";
pub const ISSUES_FAILURE_NETWORK: &str = "The tracker could not be reached";
pub const ISSUES_FAILURE_INVALID_RESPONSE: &str = "The tracker sent an unreadable response";
pub const ISSUES_FAILURE_CONNECTION: &str = "The tracker connection is unavailable";

pub fn issues_failure_read(cause: &str) -> String {
    format!("The tracker could not be read ({cause})")
}

pub fn issues_failure_rate_limited(seconds: u64) -> String {
    format!("The tracker rate limited the request; retry in {seconds} s")
}

pub fn issues_failure_setting(reason: &str) -> String {
    format!("Check the tracker connection: {reason}")
}
pub fn issues_failure_field(path: &str) -> String {
    format!("The tracker sent an unreadable response in {path}")
}
pub const ISSUE_DETAILS_CLOSE: &str = "Close details";
pub const ISSUES_SOURCE_ALL: &str = "All sources";
pub const ISSUES_SOURCE_GITHUB: &str = "GitHub";
pub const ISSUES_SOURCE_GITLAB: &str = "GitLab";
pub const ISSUES_SOURCE_FORGEJO: &str = "Forgejo";
pub const ISSUES_SOURCE_YOUTRACK: &str = "YouTrack";
pub const ISSUES_SOURCE_JIRA: &str = "Jira";
pub const ISSUES_SOURCE_UNKNOWN: &str = "Unknown source";
pub const ISSUE_FIELD_PROJECT: &str = "Project";
pub const ISSUE_FIELD_STATE: &str = "State";
pub const ISSUE_FIELD_TYPE: &str = "Type";
pub const ISSUE_FIELD_REPORTER: &str = "Reporter";
pub const ISSUE_FIELD_ASSIGNEES: &str = "Assignees";
pub const ISSUE_LABELS: &str = "Labels";
pub const ISSUE_TAGS_OVERFLOW: &str = "...";
pub const ISSUE_ALL_TAGS: &str = "All labels";
pub const ISSUE_MORE_NOT_SHOWN: &str = "more not shown";

pub fn and_more_not_shown(shown: &str) -> String {
    format!("{shown}, {ISSUE_MORE_NOT_SHOWN}")
}
pub const ISSUE_BRANCHES: &str = "Branches";
pub const ISSUE_LINKED_ISSUES: &str = "Linked issues";
pub const ISSUE_LINKED_PULL_REQUESTS: &str = "Linked pull requests";
pub const ISSUE_COMMENTS: &str = "Comments";
pub const ISSUE_COMMENT_PLACEHOLDER: &str = "Write a comment";
pub const ISSUE_COMMENTED: &str = "Comment posted.";
pub const ISSUE_COMMENT_FAILED: &str = "Could not post the comment";
pub const ISSUE_COMMENT_UNCERTAIN: &str =
    "The comment may have been posted. Check the issue in the browser before you post it again.";
pub const JOB_POSTING_ISSUE_COMMENT: &str = "Posting comment";
pub const JIRA_ACTIONS: &str = "Jira actions";
pub const JIRA_PREPARE_FLOW: &str = "Prepare agent flow";
pub const JIRA_LOAD_TRANSITIONS: &str = "Load transitions";
pub const JIRA_COMMENT_PLACEHOLDER: &str = "Comment on the Jira issue";
pub const JIRA_COMMENT: &str = "Comment";
pub const JIRA_PR_URL_PLACEHOLDER: &str = "Pull request URL (https)";
pub const JIRA_PR_TITLE_PLACEHOLDER: &str = "Pull request title";
pub const JIRA_LINK_PR: &str = "Link pull request";
pub const JOB_LOADING_ISSUE_TRANSITIONS: &str = "Loading issue statuses";
pub const JOB_APPLYING_ISSUE_TRANSITION: &str = "Updating issue status";
pub const JOB_COMMENTING_JIRA_ISSUE: &str = "Commenting on Jira issue";
pub const JOB_LINKING_JIRA_PR: &str = "Linking pull request to Jira issue";
pub const ISSUE_TRANSITIONS_FAILED: &str = "Could not load the issue statuses";
pub const ISSUE_TRANSITION_FAILED: &str = "Could not update the issue status";
pub const JIRA_COMMENT_FAILED: &str = "Could not comment on the Jira issue";
pub const JIRA_LINK_FAILED: &str = "Could not link the pull request to the Jira issue";
pub const ISSUE_TRANSITIONED: &str = "Issue status updated.";
pub const JIRA_COMMENTED: &str = "Jira comment posted.";
pub const JIRA_PR_LINKED: &str = "Pull request linked to the Jira issue.";
pub const ISSUES_COLUMN_ID: &str = "ID";
pub const ISSUES_COLUMN_TITLE: &str = "Title";
pub const ISSUES_COLUMN_STATE: &str = "State";
pub const ISSUES_COLUMN_PRIORITY: &str = "Priority";
pub const ISSUES_COLUMN_ASSIGNEE: &str = "Assignee";
pub const ISSUES_COLUMN_SOURCE: &str = "Source";
pub const ISSUES_COLUMN_UPDATED: &str = "Updated";
pub const ISSUES_SAVED_QUERIES: &str = "Saved JQL · T";
pub const ISSUES_CACHED: &str = "Showing local issues";
pub const ISSUES_CACHE_READ_FAILED: &str = "Could not read local issues";
pub const ISSUES_MARK_FAILED: &str = "Could not save local triage mark";
pub const ISSUES_SHORTCUT_HINT: &str = "\u{2191}/\u{2193} select \u{b7} Enter details    Space Triage & advance    U Unmark    H Hide triaged    R Refresh";
pub const ISSUE_ACTION_BUSY: &str = "Another issue action is still running";
pub const ISSUE_STATUS_LOADING: &str = "Loading statuses";
pub const ISSUE_STATUS_EMPTY: &str = "No status changes available";
pub const ISSUE_STATUS_STALE: &str = "The issue list changed; open the status menu again";
pub const ISSUE_TRANSITION_OPEN: &str = "Open";
pub const ISSUE_TRANSITION_CLOSED: &str = "Closed";
pub const ISSUE_TRANSITION_NOT_PLANNED: &str = "Closed as not planned";
pub const ISSUE_MORE_ACTIONS: &str = "Issue actions";
pub const ISSUE_DESCRIPTION_JOB: &str = "Loading issue description";
pub const ISSUE_DESCRIPTION_FAILED: &str = "Could not load the issue description";
pub const ISSUE_PILL_JOB: &str = "Loading issue";
pub const ISSUE_PILL_FAILURE: &str = "Could not load the issue";
pub const ISSUE_PILL_NOT_FOUND: &str = "The issue was not found in the tracker";
pub const ISSUE_PILL_SIGN_IN: &str = "Sign in to the issue tracker to preview this issue";
pub const ISSUE_PILL_UNAVAILABLE: &str = "The issue tracker could not be reached";
pub const PROVIDER_REFERENCE_JOB: &str = "Opening provider reference";
pub const PROVIDER_REFERENCE_FAILURE: &str = "Could not open the provider reference";
pub const PROVIDER_LINK_JOB: &str = "Resolving the repository provider";
pub const ACCOUNT_EMAILS_JOB: &str = "Resolving author profile pictures";
pub const ACCOUNT_EMAILS_FAILURE: &str = "Could not resolve author profile pictures";
pub const PROVIDER_LINK_FAILURE: &str = "Could not resolve the repository provider";
pub const PROVIDER_CARD_AUTHOR: &str = "Author";
pub const PROVIDER_CARD_BRANCHES: &str = "Branches";
pub const PROVIDER_CARD_CHECKS: &str = "Checks";
pub const PROVIDER_CARD_NO_REVIEW: &str = "No review decision";

pub fn issue_comment_line(author: Option<&str>, body: &str) -> String {
    match author {
        Some(author) => format!("{author}{}{body}", super::DETAIL_SEPARATOR),
        None => body.to_owned(),
    }
}

pub fn issue_linked_line(link_type: &str, id: &str, summary: &str) -> String {
    format!("{link_type} {id}{}{summary}", super::DETAIL_SEPARATOR)
}

pub fn issue_relation(relation: &str, count: usize) -> String {
    let mut letters = relation.chars();
    let first: String = letters.next().into_iter().flat_map(char::to_uppercase).collect();
    format!("{first}{}{}{count}", letters.as_str(), super::DETAIL_SEPARATOR)
}

pub fn provider_card_checks(
    success: i64,
    failure: i64,
    cancelled: i64,
    neutral: i64,
    pending: i64,
) -> String {
    let cancelled = super::cancelled_checks(Some(cancelled));
    format!(
        "{success} passed, {failure} failed{cancelled}, {neutral} neutral or skipped, {pending} pending"
    )
}

pub fn issue_source_label(connection: &str, project: &str) -> String {
    format!("{connection}{}{project}", super::DETAIL_SEPARATOR)
}

pub fn issue_source_chosen(label: &str) -> String {
    format!("\u{2713} {label}")
}

pub fn provider_card_link(id: &str, title: &str) -> String {
    format!("{id}{}{title}", super::DETAIL_SEPARATOR)
}
pub const JIRA_APPLY_TRANSITION: &str = "Transition";

pub const TRIAGE_VIEW: &str = "Next view";
pub const TRIAGE_SYNC: &str = "Save & sync";
pub const TRIAGE_FAILED: &str = "Jira operation failed";
pub const TRIAGE_JQL: &str = "JQL · project = PROJ ORDER BY updated DESC";
pub const TRIAGE_SEARCH: &str = "Search local tickets";
pub const TRIAGE_ASSIGN: &str = "Assign · me, account ID or unassign";
pub const TRIAGE_PRIORITY: &str = "Priority name";
pub const TRIAGE_STATUS: &str = "Transition name or ID";
pub const TRIAGE_APPLY: &str = "Apply";
pub const TRIAGE_CANCEL: &str = "Cancel";
pub const TRIAGE_EMPTY: &str = "Enter JQL to save your first view.";
pub const TRIAGE_NO_STATUS: &str = "Enter a transition name or ID to verify on publish";
pub const TRIAGE_KEYS: &str = "Keyboard shortcuts";
pub const TRIAGE_KEY_LIST: &[&str] = &[
    "J / K  navigate    Space  triage    U  unmark    Z  undo    Esc  back",
    "/  search    F  filters    H  hide triaged    V  view    R  sync",
    "C  comment    A  assign    P  priority    S  status",
    "Q  JQL    T  account    O  outbox",
];
pub const TRIAGE_PARTIAL: &str = "Partial details";
pub const TRIAGE_ALL: &str = "Show triaged";
pub const TRIAGE_HIDE: &str = "Hide triaged";
pub fn triage_progress(reviewed: usize, total: usize, age: String) -> String {
    format!("{reviewed}/{total} triaged  ·  Synced {age}")
}
pub const TRIAGE_STALE: &str = "Saved results need a refresh";
pub const TRIAGE_JQL_LABEL: &str = "Edit JQL";
pub const TRIAGE_REFRESH: &str = "Refresh · R";

pub const TRIAGE_FILTERS: &str = "Build filter";
pub const TRIAGE_ME: &str = "Assigned to me";
pub const TRIAGE_ACTIVE: &str = "Active sprints";
pub const TRIAGE_NEXT: &str = "Future sprints";
pub const TRIAGE_NO_SPRINT: &str = "No sprint";
pub const TRIAGE_NO_LABELS: &str = "No labels";
pub const TRIAGE_CLEAR: &str = "Clear";
pub const TRIAGE_FILTER_NAMES: [&str; 7] =
    ["Project", "Type", "Status", "Assignee", "Priority", "Label", "Sprint"];
pub const TRIAGE_CREATED: &str = "Created";
pub const TRIAGE_UPDATED: &str = "Last updated";
pub const TRIAGE_DESCRIPTION: &str = "Description";
pub const TRIAGE_FILES: &str = "Attachments";
pub const TRIAGE_COMMENTS: &str = "Comments";
pub const TRIAGE_MARK: &str = "Triage · Space";
pub const TRIAGE_UNMARK: &str = "Unmark · U";
pub const TRIAGE_CHANGED: &str = "Updated since triage";
pub const TRIAGE_DONE: &str = "Triaged locally";

pub const TRIAGE_POINTS: &str = "Points";

pub const TRIAGE_READY: &str = "Choose filters or enter JQL";
pub const TRIAGE_PROJECT: &str = "Project key";
pub const TRIAGE_ADD: &str = "Add project";
pub fn attachment_label(name: &str, size: u64) -> String {
    format!("{name}  ·  {size} B")
}

pub const fn jira_field_label(kind: shared_types::JiraFieldKind) -> &'static str {
    match kind {
        shared_types::JiraFieldKind::Parent => "Parent",
        shared_types::JiraFieldKind::Components => "Components",
        shared_types::JiraFieldKind::FixVersions => "Fix versions",
        shared_types::JiraFieldKind::Sprint => "Sprint",
        shared_types::JiraFieldKind::OriginalEstimate => "Original estimate",
        shared_types::JiraFieldKind::TimeTracking => "Time tracking",
    }
}

pub const TRIAGE_MORE: &str = "More fields";
pub const TRIAGE_DETAILS: &str = "Details";
pub const TRIAGE_SUBTASKS: &str = "Subtasks";
pub const TRIAGE_PR_ERROR: &str = "Could not read local pull request links";
pub fn triage_pr(number: u64, title: &str) -> String {
    format!("#{number}  {title}")
}

pub const JIRA_DEVELOPMENT: &str = "Development";

pub const JIRA_LOCAL_COMMENT: &str = "You · pending";
pub const JIRA_QUEUE_SAVE: &str = "Queue change";
pub const JIRA_QUEUE_AUTO_SAVE: &str = "Queue and publish";
pub const JIRA_QUEUE_AUTO: &str = "Enable automatic publishing";
pub const JIRA_QUEUE_MANUAL: &str = "Switch to manual publishing";
pub const JIRA_QUEUE_PUBLISH: &str = "Publish queued";
pub const JIRA_QUEUE_UNDO: &str = "Undo last · Z";
pub const JIRA_QUEUE_KEEP: &str = "Keep mine";
pub const JIRA_QUEUE_REMOTE: &str = "Use Jira";
pub const JIRA_QUEUE_EMPTY: &str = "No pending changes";
pub const JIRA_QUEUE_ENTRY_FAILED: &str = "A queued Jira change needs attention";
pub const JOB_UPDATING_JIRA_OUTBOX: &str = "Updating Jira outbox";
pub const JOB_LOADING_JIRA_ATTACHMENT: &str = "Loading Jira attachment";
pub const JOB_SYNCING_JIRA: &str = "Syncing Jira";
pub const JOB_LOADING_JIRA_TRIAGE: &str = "Loading Jira triage";
pub const JOB_OPENING_JIRA_TRIAGE: &str = "Opening Jira triage";
pub const JOB_LOADING_JIRA_LINKS: &str = "Loading Jira issue links";
pub const JIRA_QUEUE_FAILED: &str = "Could not update the Jira outbox";
pub const JIRA_QUEUE_SIGN_IN_REQUIRED: &str = "Sign in to Jira again to update the outbox";
pub const JIRA_QUEUE_UNCERTAIN: &str = "Delivery unknown. Check Jira before retrying.";
pub const JIRA_QUEUE_RESEND: &str = "Queue again";
pub const JIRA_QUEUE_RESEND_COMMENT: &str = "Post again, may duplicate";
pub const JIRA_QUEUE_PENDING: &str = "Queued";
pub const JIRA_QUEUE_CONFLICT: &str = "Conflict";
pub const JIRA_QUEUE_REJECTED: &str = "Failed";
pub const JIRA_QUEUE_AUTO_ON: &str = "Auto";
pub const JIRA_QUEUE_AUTO_OFF: &str = "Manual";
pub fn jira_queue_title(count: usize, attention: usize, automatic: bool) -> String {
    let mode = if automatic { JIRA_QUEUE_AUTO_ON } else { JIRA_QUEUE_AUTO_OFF };
    if attention > 0 {
        format!(
            "{count} pending · {} · {mode}",
            super::plural(attention, "needs review", "need review")
        )
    } else {
        format!("{count} pending · {mode}")
    }
}
pub fn jira_entry_failure(key: &str, error: JiraEntryError) -> String {
    let reason = match error {
        JiraEntryError::InvalidEdit => "The change is not valid",
        JiraEntryError::Interrupted => "Check Jira before retrying this interrupted update",
        JiraEntryError::CheckFailed => "Could not check the current Jira issue",
        JiraEntryError::PreviewUnavailable => "Jira returned an unreadable answer for the issue",
        JiraEntryError::Rejected => "Jira rejected this update",
        JiraEntryError::Unconfirmed => "Check Jira before retrying this unconfirmed update",
        JiraEntryError::TransitionUnavailable => "Choose an available Jira transition",
        JiraEntryError::FieldChanged => "The field changed in Jira",
    };
    format!("{key}  ·  {reason}")
}
pub fn jira_conflict_values(base: &str, remote: &str) -> String {
    format!("Previously {base}  ·  Jira now {remote}")
}
pub fn jira_edit_title(key: &str, field: &str, value: &str) -> String {
    format!("{key}  ·  {field}  →  {value}")
}

pub const TRIAGE_LIMIT: &str = "Maximum issues for this filter";
pub const TRIAGE_INVALID_LIMIT: &str = "Invalid issue limit";
pub const TRIAGE_NARROW: &str = "Maximum reached. Narrow the filter to see other issues.";
pub fn triage_limit_range(max: usize) -> String {
    format!("Enter a whole number from 1 to {max}.")
}
pub fn triage_limit(limit: usize) -> String {
    format!("Limit {limit} · L")
}
pub fn triage_more(next: usize) -> String {
    format!("Increase to {next} · M")
}
pub fn triage_limited(loaded: usize) -> String {
    format!(
        "Showing the first {}. More match this filter.",
        super::plural(loaded, "issue", "issues")
    )
}
pub const TRIAGE_CUSTOM_LIMIT: &str = "Set limit…";

pub const ISSUES_POINTS_SHORT: &str = "Pts";
pub const ISSUES_PRIORITY_SHORT: &str = "Pri";

pub const ISSUE_BACK_TO_SAVED_QUERY: &str = "Back to saved query";

pub fn issue_back_to(key: &str) -> String {
    format!("Back to {key}")
}
pub fn issue_parent_of(key: &str) -> String {
    format!("Subtask of {key}")
}
pub fn issue_subtasks_progress(resolved: u32, total: u32) -> String {
    format!("{resolved} of {total} done")
}
pub const ISSUE_COMMENTS_OLDEST: &str = "Oldest first";
pub const ISSUE_COMMENTS_NEWEST: &str = "Newest first";
pub const ISSUE_COMMENT_SHOW_WHOLE: &str = "Show whole comment";
pub const ISSUE_COMMENT_SHOW_LESS: &str = "Show less";
pub fn issue_linked_folded(count: usize) -> String {
    format!("{count} more")
}
