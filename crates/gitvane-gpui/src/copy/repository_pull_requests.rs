use crate::model::FacetRefusal;
pub const REPO_PR_OPEN: &str = "Pull requests";
pub const REPO_PR_OPEN_BROWSER: &str = "Open in browser";
pub const REPO_PR_EMPTY: &str = "No pull requests match this filter.";
pub const REPO_PR_LOCAL_TITLE: &str = "Local pull requests";
pub const REPO_PR_LOCAL_EMPTY: &str = "No local pull requests yet.";
pub const REPO_PR_LOCAL_OPEN: &str = "Open";
pub const REPO_PR_LOCAL_MERGED: &str = "Merged";
pub const REPO_PR_LOCAL_REVISION: &str = "Revision ";
pub const REPO_PR_LOCAL_SEPARATOR: &str = " · ";
pub const REPO_PR_SYNC_PARTIAL: &str = "Pull request sync is incomplete. Sync again to finish.";
pub const REPO_PR_SYNC_FAILED_STATUS: &str = "Pull request sync did not complete.";
pub const REPO_PR_SYNC_UNSUPPORTED: &str = "This provider does not support pull request sync.";
pub const REPO_PR_NUMBER_INVALID: &str = "provider returned a non-positive pull request number";
pub const REPO_PR_SYNC: &str = "Sync";
pub const REPO_PR_STALE_REMOTE_CODE: &str = "stale-remote";
pub const REPO_PR_LOCAL_LISTING_CODE: &str = "local-listing";
pub const REPO_PR_AMBIGUOUS: &str = "Multiple provider repositories match this checkout";
pub const REPO_PR_AMBIGUOUS_PREFIX: &str = "Candidate repositories: ";
pub const REPO_PR_AMBIGUOUS_SEPARATOR: &str = ", ";
pub const REPO_PR_STALE_REMOTE_PREFIX: &str = "This repository moved on the provider from ";
pub const REPO_PR_STALE_REMOTE_TO: &str = " to ";
pub const REPO_PR_STALE_REMOTE_SUFFIX: &str =
    ". Pull requests still load; update the git remote of this checkout to the new URL.";
pub const REPO_PR_NOT_LINKED: &str = "Not linked to a pull request provider";
pub const REPO_PR_NOT_LINKED_UNAVAILABLE: &str =
    "This repository is unavailable. Reopen it to see its pull requests.";
pub const REPO_PR_NOT_LINKED_SUPERSEDED: &str =
    "The provider link for this repository was replaced. Reopen it to use the new link.";
pub const REPO_PR_NOT_LINKED_REMOTE_SESSION: &str =
    "Reconnect to the remote session to see this repository’s pull requests.";
pub const REPO_PR_NOT_LINKED_UNRECOGNIZED: &str =
    "None of this checkout’s remotes point to a recognized provider host.";
pub const REPO_PR_NOT_LINKED_HOST: &str =
    "Connect a provider account for this repository host to see its pull requests.";
pub const REPO_PR_NOT_LINKED_ACCOUNT: &str =
    "No connected account in this session matches the linked provider host.";
pub const REPO_PR_NOT_LINKED_UNVERIFIED: &str =
    "This repository is not visible to the connected account.";
pub const REPO_PR_NOT_LINKED_SIGN_IN: &str =
    "Sign in again to the provider account for this repository to see its pull requests.";
pub const REPO_PR_NOT_LINKED_CREDENTIAL_STORE: &str = "The system credential store is unavailable. Unlock it or restart it to see this repository’s pull requests.";
pub const REPO_PR_LOAD_FAILED: &str = "Could not load repository pull requests";
pub const REPO_PR_SYNC_FAILED: &str = "Could not sync repository pull requests";
pub const REPO_PR_CI_FAILED: &str = "Could not load CI trends";
pub const JOB_LOADING_REPO_PRS: &str = "Loading repository pull requests";
pub const REPO_PR_LOAD_MORE_FAILED: &str = "Could not load more pull requests";
pub const JOB_LOADING_MORE_REPO_PRS: &str = "Loading more pull requests";
pub const OUTBOX_REPLAY_FAILED: &str = "Could not send queued review actions";
pub const OUTBOX_REPLAY_HELD: &str = "Some queued review actions need attention: they conflict with the pull request or could not be confirmed.";
pub const JOB_REPLAYING_OUTBOX: &str = "Sending queued review actions";
pub const JOB_SYNCING_REPO_PRS: &str = "Syncing repository pull requests";
pub const MESSAGE_SYNC_PAGE_SMALLER_RETRY: &str =
    "Pull request sync retried with a smaller page, page size ";
pub const JOB_LOADING_CI_INSIGHTS: &str = "Loading CI trends";
pub const CI_RUN_READ_FAILED: &str = "CI run details could not be read";
pub const CI_TITLE: &str = "CI trends";
pub const CI_REFRESH: &str = "Refresh trends";
pub const CI_SLOWEST_JOBS: &str = "Slowest jobs · last 2 heads";
pub const CI_RUNS_ON: &str = " runs on ";
pub const CI_HEAD_PREFIX: &str = "head ";
pub const CI_FLAKY_SUFFIX: &str = " flaky";
pub const CI_RUN_TIME_INVALID: &str = "A CI run reports a completion time that is out of range.";
pub const CI_NO_DURATIONS: &str = "No completed job durations are available.";
pub const CI_NO_RUNS: &str = "No completed runs";
pub const CI_PERCENT_SUFFIX: &str = "%";
pub const CI_SECONDS_SUFFIX: &str = "s";
pub const CI_MINUTES_SUFFIX: &str = "m";
pub const CI_UNAVAILABLE_REPOSITORY: &str = "CI trends are unavailable for this repository.";
pub const CI_UNAVAILABLE_REMOTE_SESSION: &str =
    "The remote session is unavailable. Reconnect to load CI trends.";
pub const CI_UNAVAILABLE_PROVIDER: &str =
    "The provider is unavailable. Retry when the connection returns.";
pub const CI_UNAVAILABLE_NO_HISTORY: &str = "No check history is available for this branch.";
pub const CI_UNAVAILABLE_INCOMPLETE: &str =
    "The available check history is incomplete. Retry later.";
pub const REPO_PR_LOCAL_BASE: &str = "Base";
pub const REPO_PR_LOCAL_BRANCH_PLACEHOLDER: &str = "Select a branch";
pub const REPO_PR_LOCAL_HEAD: &str = "Head";
pub const REPO_PR_LOCAL_TITLE_FIELD: &str = "Title";
pub const REPO_PR_LOCAL_TITLE_PLACEHOLDER: &str = "Describe the change";
pub const REPO_PR_LOCAL_CREATE: &str = "Create local pull request";
pub const REPO_PR_LOCAL_CREATE_FAILED: &str = "The local pull request could not be created";
pub const JOB_CREATING_LOCAL_PR: &str = "Creating local pull request";
pub const REPO_PR_LOCAL_INCOMPLETE: &str = "Base, head and title are all required";
pub const REPO_PR_LOCAL_TITLE_TOO_LONG: &str = "The title is too long";
pub const REPO_PR_LOCAL_SAME_BRANCH: &str = "Base and head must differ";
pub const REPO_PR_LOCAL_BUSY: &str = "The local pull request reference is busy; try again";
pub const REPO_PR_LOCAL_EXISTS: &str = "A local pull request with this id already exists";
pub const REPO_PR_SEARCH_PLACEHOLDER: &str = "Search pull requests…";
pub const REPO_PR_FACET_FILTER_PLACEHOLDER: &str = "Filter values…";
pub const PR_FACET_AUTHOR: &str = "Author";
pub const PR_FACET_ASSIGNEE: &str = "Assignee";
pub const PR_FACET_LABEL: &str = "Label";
pub const PR_FACET_REVIEWS: &str = "Reviews";
pub const PR_FACET_CI: &str = "CI";
pub const PR_FACET_SORT: &str = "Sort";
pub const PR_FACET_SORT_PREFIX: &str = "Sort: ";
pub const PR_FACET_EMPTY: &str = "No matching values in the loaded pull requests.";
pub const PR_QUERY_HINT_UNKNOWN: &str = "Unknown qualifier";
pub const REPO_PR_SEARCH_REFUSED: &str = "Search refused";
pub const PR_VIEW_NEGATED_ANYTHING: &str =
    "is:pr matches every pull request and cannot be negated.";
pub const PR_VIEW_GROUP_UNBALANCED: &str = "Parentheses are not balanced.";
pub const PR_VIEW_GROUP_TOO_DEEP: &str = "Parentheses are nested too deeply.";
pub const PR_QUERY_HINT_INVALID: &str = "is not a valid value";
pub const PR_QUERY_HINT_DID_YOU_MEAN: &str = "— did you mean";
pub const PR_QUERY_HINT_QUESTION: &str = "?";
pub const PR_QUERY_HINT_IGNORED: &str = "Ignored for now; results are not blocked.";

pub fn pr_query_term_limit(limit: usize) -> String {
    format!("Only the first {limit} terms are used; extra terms are ignored.")
}
pub const PR_QUERY_DESC_IS: &str = "State or flag";
pub const PR_QUERY_DESC_AUTHOR: &str = "Pull requests opened by a user";
pub const PR_QUERY_DESC_ASSIGNEE: &str = "Assigned to a user";
pub const PR_QUERY_DESC_REVIEW_REQUESTED: &str = "Review requested from a user";
pub const PR_QUERY_DESC_TEAM_REVIEW_REQUESTED: &str = "Review requested from a team";
pub const PR_QUERY_DESC_REVIEWED_BY: &str = "Already reviewed by a user";
pub const PR_QUERY_DESC_LABEL: &str = "Has a label";
pub const PR_QUERY_DESC_CI: &str = "CI state";
pub const PR_QUERY_DESC_REVIEW: &str = "Review status";
pub const PR_QUERY_DESC_BASE: &str = "Target branch";
pub const PR_QUERY_DESC_HEAD: &str = "Source branch";
pub const PR_QUERY_DESC_STACK: &str = "Member of a PR stack";
pub const PR_QUERY_DESC_SORT: &str = "Sort order";
pub const PR_QUERY_DESC_STATE: &str = "Open, closed, merged or locked";
pub const PR_QUERY_DESC_DRAFT: &str = "Draft pull requests (yes or no)";
pub const PR_QUERY_DESC_NO: &str = "Missing assignee or label";
pub const PR_QUERY_DESC_APPROVED_BY: &str = "Approved by a user";
pub const PR_QUERY_DESC_INVOLVES: &str = "Authored, assigned or reviewed by a user";
pub const PR_QUERY_DESC_REPO: &str = "Repository name contains";
pub const PR_QUERY_DESC_REPO_ID: &str = "Provider repository id";
pub const PR_QUERY_DESC_HEAD_OID: &str = "Head commit id";
pub const PR_QUERY_DESC_STACKED_ON: &str = "Stacked on a user's branches";
pub const PR_QUERY_DESC_CREATED: &str = "Created date or range";
pub const PR_QUERY_DESC_UPDATED: &str = "Updated date or range";
pub const PR_QUERY_DESC_MERGED: &str = "Merged date or range";
pub const PR_QUERY_DESC_CLOSED: &str = "Closed date or range";
pub const PR_QUERY_DESC_COMMENTS: &str = "Comment count or range";
pub const PR_QUERY_DESC_UNSUPPORTED: &str = "Not supported";
pub const REPO_PR_STATE_OPEN: &str = "Open";
pub const REPO_PR_STATE_CLOSED: &str = "Closed";
pub const REPO_PR_STATE_MERGED: &str = "Merged";
pub const REPO_PR_STATE_ALL: &str = "All";
pub const REPO_PR_EMPTY_ALL: &str =
    "No pull requests are cached. Sync this repository to load them.";
pub const REPO_PR_STATE_LOCKED: &str = "Locked";
pub const REPO_PR_NO_MATCH: &str = "No pull requests match";
pub const REPO_PR_CLEAR_FILTERS: &str = "Clear filters";
pub const REPO_PR_SHOW_OPEN_ONLY: &str = "Show open only";
pub const REPO_PR_SHOW_ALL_STATES: &str = "Show all states";
pub const REPO_PR_COUNT_PARTIAL_SUFFIX: &str = "+";
pub const REPO_PR_VIEWER_UNAVAILABLE: &str =
    "Could not read provider accounts; review filters are unavailable";
pub const REPO_PR_TEAMS_UNAVAILABLE: &str =
    "Could not read stored teams; team review requests are not counted";
pub const REPO_PR_NEVER_SYNCED: &str = "Not synced yet";
pub const REPO_PR_OPEN_REVIEW: &str = "Open review";
pub const REPO_PR_MERGEABLE: &str = "Mergeable";
pub const REPO_PR_NO_CONFLICTS: &str = "No conflicts";
pub const REPO_PR_CONFLICTING: &str = "Has conflicts";
pub const REPO_PR_MERGEABILITY_UNKNOWN: &str = "Merge status unknown";
pub const REPO_PR_REVIEWER_REQUESTED: &str = "Requested";
pub const REPO_PR_REVIEWER_PENDING: &str = "Pending";
pub const REPO_PR_REVIEWER_COMMENTED: &str = "Commented";
pub const REPO_PR_REVIEWER_APPROVED: &str = "Approved";
pub const REPO_PR_REVIEWER_CHANGES_REQUESTED: &str = "Changes requested";
pub const REPO_PR_REVIEWER_DISMISSED: &str = "Dismissed";
pub fn repo_pr_created(ago: &str) -> String {
    format!("Created {ago}")
}
pub fn repo_pr_updated(ago: &str) -> String {
    format!("Updated {ago}")
}

pub const REPO_PR_NO_LOCAL_BRANCHES: &str = "No local branches";

pub fn repo_pr_empty(state: &str) -> String {
    format!(
        "No {} pull requests are cached. Sync this repository to load them.",
        state.to_lowercase()
    )
}

pub fn repo_pr_synced(ago: &str) -> String {
    format!("Synced {ago}")
}

pub fn cancelled_checks(count: Option<i64>) -> String {
    match count {
        Some(count @ 1..) => format!(", {count} cancelled"),
        Some(_) | None => String::new(),
    }
}

pub fn repo_pr_checks(success: i64, failure: i64, cancelled: Option<i64>, pending: i64) -> String {
    let cancelled = cancelled_checks(cancelled);
    format!("{success} passed, {failure} failed{cancelled}, {pending} pending")
}

pub const REPO_PR_STACK_COLLAPSE: &str = "Collapse stack";
pub const REPO_PR_STACK_EXPAND: &str = "Expand stack";

pub fn repo_pr_stack_hidden(count: usize) -> String {
    format!("+{count} hidden")
}

pub fn repo_pr_stack_row(designation: &str) -> String {
    format!("stack: {designation}")
}

pub fn repo_pr_comments(count: i64) -> String {
    super::plural(count, "comment", "comments")
}

pub fn repo_pr_branches(head: Option<&str>, base: &str) -> String {
    match head {
        Some(head) => format!("{head} → {base}"),
        None => format!("No branch → {base}"),
    }
}
pub const REPO_PR_SELECT_PROMPT: &str = "Select a pull request";
pub const REPO_PR_SELECT_DETAIL: &str =
    "Its branches, checks and reviewers appear here, with every action one click away.";
pub const REPO_PR_META_SEPARATOR: &str = " · ";
pub const REPO_PR_MORE: &str = "More";
pub const REPO_PR_COPY_LINK: &str = "Copy link";
pub const REPO_PR_COPY_REFERENCE: &str = "Copy reference";
pub const REPO_PR_SECTION_BRANCHES: &str = "Branches";
pub const REPO_PR_SECTION_REVIEWERS: &str = "Reviewers";
pub const REPO_PR_SECTION_CONVERSATION: &str = "Conversation";
pub const REPO_PR_CONVERSATION_FAILED: &str = "Could not load the pull request conversation";
pub const REPO_PR_CONVERSATION_TIMESTAMP_INVALID: &str = "Comment time is not a valid timestamp";
pub const JOB_LOADING_REPO_PR_CONVERSATION: &str = "Loading pull request conversation";
pub const REPO_PR_SECTION_CHECKS: &str = "Checks";
pub const REPO_PR_SECTION_LABELS: &str = "Labels";
pub const REPO_PR_SECTION_STACK: &str = "Stack";
pub const REPO_PR_SECTION_ISSUES: &str = "Issues";
pub const REPO_PR_SECTION_DESCRIPTION: &str = "Description";
pub const REPO_PR_CHECKS_PASSED: &str = "Passed";
pub const REPO_PR_CHECKS_FAILED: &str = "Failed";
pub const REPO_PR_CHECKS_PENDING: &str = "Pending";
pub const REPO_PR_REVIEWER_STATE: &str = "State";

pub const AVATAR_CLIENT_UNAVAILABLE: &str = "Profile pictures are unavailable";
pub const AVATAR_DECODE_FAILED: &str = "Profile picture decoding worker failed";

pub fn avatar_fetch_failed(host: &str) -> String {
    format!("Could not load profile pictures from {host}")
}

pub const AVATAR_LOAD_FAILED: &str = "Could not load a profile picture";
pub const AVATAR_CONNECTION_UNAVAILABLE: &str = "no connection is known for this picture";
pub const AVATAR_CONNECTION_URL_INVALID: &str = "the connection address is not a valid https URL";
pub const AVATAR_URL_INVALID: &str = "the picture address is not a valid https URL";
pub const AVATAR_HOST_NOT_PERMITTED: &str = "the picture host is not permitted for this connection";
pub const AVATAR_REDIRECT_REFUSED: &str = "the picture host answered with a redirect";
pub const AVATAR_REFUSED: &str =
    "the picture host refused the request or sent an unsupported format";
pub const AVATAR_INVALID_IMAGE: &str = "the picture is not a valid image";
pub const REPO_PR_SELF_REVIEWED: &str = "self-reviewed";
pub const REPO_PR_UPDATED_PREFIX: &str = "upd ";
pub const REPO_PR_SECTION_ASSIGNEES: &str = "Assignees";
pub const PR_FACET_ASSIGNED_TO_YOU: &str = "Assigned to you";
pub const PR_FACET_CI_SUCCESS: &str = "Passing";
pub const PR_FACET_CI_FAILURE: &str = "Failing";
pub const PR_FACET_CI_PENDING: &str = "Pending";
pub const PR_FACET_REVIEW_NONE: &str = "No reviews";
pub const PR_FACET_REVIEW_REQUIRED: &str = "Review required";
pub const PR_FACET_REVIEW_CHANGES: &str = "Changes requested";
pub const PR_FACET_REVIEW_APPROVED: &str = "Approved";
pub const PR_FACET_REVIEWED_BY_YOU: &str = "Reviewed by you";
pub const PR_FACET_AWAITING_YOUR_REVIEW: &str = "Awaiting your review";
pub const PR_FACET_SORT_NEWEST: &str = "Newest";
pub const PR_FACET_SORT_OLDEST: &str = "Oldest";
pub const PR_FACET_SORT_UPDATED: &str = "Recently updated";
pub const PR_FACET_SORT_COMMENTS: &str = "Most commented";
pub const PR_FACET_SORT_SIZE: &str = "Largest diff";
pub const PR_FACET_EDIT_REFUSED: &str =
    "This filter cannot be edited from the menu; edit it in the query box.";
pub const PR_FACET_TERM_LIMIT: &str = "The query already holds the maximum number of terms.";
pub const PR_FACET_OPEN_QUOTE: &str =
    "The query has an unclosed quote; close it in the query box first.";
pub fn facet_edit_refused(refusal: FacetRefusal) -> &'static str {
    match refusal {
        FacetRefusal::NotEditable => PR_FACET_EDIT_REFUSED,
        FacetRefusal::TermLimit => PR_FACET_TERM_LIMIT,
        FacetRefusal::OpenQuote => PR_FACET_OPEN_QUOTE,
    }
}
pub const PR_QUERY_EDIT_REFUSED: &str = "The query edit was not applied.";
pub const PR_QUERY_EDIT_STALE: &str =
    "The query changed before the edit could apply; try the edit again.";

pub const PR_VIEW_REVIEW_REQUESTED_NAME: &str = "Review requested";
pub const PR_VIEW_REVIEW_REQUESTED_QUERY: &str = "review-requested:@me";
pub const PR_VIEW_MY_TEAMS_NAME: &str = "My teams";
pub const PR_VIEW_MY_TEAMS_QUERY: &str = "team-review-requested:@me";
pub const PR_VIEW_TEAMS_UNKNOWN_MARK: &str = "?";
pub const PR_VIEW_TEAMS_UNKNOWN_HINT: &str =
    "Team review requests are not counted: this account's teams are not known";
pub const PR_VIEW_MINE_NAME: &str = "Mine";
pub const PR_VIEW_MINE_QUERY: &str = "author:@me";
pub const PR_VIEW_DRAFTS_NAME: &str = "Drafts";
pub const PR_VIEW_DRAFTS_QUERY: &str = "is:draft";
pub const PR_VIEW_FAILING_CI_NAME: &str = "Failing CI";
pub const PR_VIEW_FAILING_CI_QUERY: &str = "ci:failure";
pub const PR_VIEW_ALL_NAME: &str = "No filter";
pub const PR_VIEW_ALL_QUERY: &str = "";
pub const PR_VIEW_SAVE: &str = "Save view";
pub const PR_TAKE_MARKED_OFFLINE: &str = "Take selected offline";
pub const PR_TAKE_REPOSITORY_OFFLINE: &str = "Keep pull requests available offline";
pub const PR_RELEASE_REPOSITORY_OFFLINE: &str = "Release offline copies";
pub const PR_RELEASE_OFFLINE_WARNING: &str = "Every offline copy of this repository's pull requests is released, including ones kept individually from the queue, multiplan or selection.";
pub fn pr_repository_offline_ready(ago: Option<&str>) -> String {
    match ago {
        Some(ago) => format!("Available offline · synced {ago}"),
        None => "Available offline".to_owned(),
    }
}
pub const PR_TAKE_REPOSITORY_NO_REPOSITORY: &str =
    "No repository is linked to this pull request list";
pub fn pr_counted_label(label: &str, count: Option<&str>) -> String {
    match count {
        Some(count) => format!("{label} {count}"),
        None => label.to_owned(),
    }
}
pub const PR_HEADER_MORE: &str = "More";
pub const PR_HEADER_SCOPE_TITLE: &str = "View";
pub const REPO_PR_SCOPE_CUSTOM: &str = "Custom";
pub const PR_VIEW_REMOVE: &str = "\u{d7}";
pub const PR_VIEW_REFUSED_PREFIX: &str = "A saved view cannot hold this qualifier: ";
pub const PR_VIEW_UNSUPPORTED_PREFIX: &str = "GitVane does not support the qualifier: ";
pub const PR_VIEW_EMPTY_QUERY: &str = "Enter a filter before saving a view.";

pub fn pr_view_unsupported(qualifier: &str) -> String {
    format!("{PR_VIEW_UNSUPPORTED_PREFIX}{qualifier}")
}

pub fn pr_view_refused(qualifier: &str) -> String {
    format!("{PR_VIEW_REFUSED_PREFIX}{qualifier}")
}

pub const PR_LOAD_MORE: &str = "Load more";
