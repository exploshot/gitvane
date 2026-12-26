pub const PR_CARD_TITLE: &str = "Pull requests";
pub const PR_NAV_PROGRAMMES: &str = "Programmes";
pub const PR_NAV_FILTERS: &str = "Filters";
pub const PR_NAV_VIEWS: &str = "Views";
pub const PR_SYNCING: &str = "Syncing…";
pub const PR_STATE_NOT_QUERYABLE: &str = "All states is not available for the dashboard inbox";
pub const PR_LOAD_FAILED: &str = "Could not load pull requests";
pub const PR_RESTORE_FAILED: &str = "Could not restore provider accounts";
pub const PR_SYNC_FAILED: &str = "Could not sync pull requests";
pub const PR_SYNC_ACCOUNT_UNKNOWN: &str = "A connected provider account";
pub const PR_SYNC_REASON_RATE_LIMITED: &str =
    "the provider primary rate limit was reached; the request will be retried";
pub const PR_SYNC_REASON_SECONDARY_RATE_LIMITED: &str =
    "the provider secondary rate limit was reached; the request will be retried";
pub const PR_SYNC_REASON_BACKGROUND_RESERVE: &str =
    "background syncing is paused to keep request budget for your own actions";
pub const PR_SYNC_REASON_CREDENTIAL: &str = "the sign-in is no longer valid or lacks the needed scope; sign in again under Settings, Accounts";
pub const PR_SYNC_REASON_NOT_FOUND: &str = "the repository was not found on the provider";
pub const PR_SYNC_REASON_TRANSPORT: &str =
    "the provider could not be reached or sent an unreadable response";
pub const PR_SYNC_REASON_REFUSED: &str =
    "the provider refused the request; check the account permissions";
pub const PR_SYNC_REASON_ACCESS_DENIED: &str = "the account or token lacks the right for this, such as write access to the repository or a token scope; check it under Settings, Accounts";
pub fn pr_refused_by_provider(provider_words: &str) -> String {
    format!("The provider refused the request and says: \"{provider_words}\"")
}

pub fn pr_provider_unreachable(host: &str) -> String {
    format!("Could not reach {host}. Check the network connection and try again")
}

pub const PR_SYNC_REASON_APP_BLOCKED: &str = "the organisation blocks OAuth apps; ask one of its owners to approve GitVane under third-party access, or connect with a personal access token";
pub const PR_SYNC_REASON_UNAVAILABLE: &str = "the provider is unavailable; try again later";
pub const PR_SYNC_REASON_INVALID_INPUT: &str = "the provider could not process the request";
pub const PR_SYNC_REASON_CONFLICT: &str = "the provider state changed; sync and try again";
pub const PR_SYNC_REASON_UNEXPECTED: &str = "the sync failed unexpectedly";
pub const PR_TARGET_LISTING_FAILED: &str = "Could not list pull request targets";
pub const PR_POLL_FAILED: &str = "Pull request updates are failing and will be retried";
pub const PR_POLL_GROUP: &str = "pull-request-updates";
pub const PR_HIDDEN_COUNT_GROUP: &str = "pull-request-hidden-count";
pub const PR_HIDDEN_COUNT_FAILED: &str = "Could not count pull requests hidden by the filter";
pub const PR_NOTICE_GROUP: &str = "pull-request-notice";
pub const PR_CI_GROUP: &str = "pull-request-ci";
pub const PR_ISSUES_GROUP: &str = "pull-request-issues";
pub const PR_CONVERSATION_GROUP: &str = "pull-request-conversation";
pub const PR_LOAD_GROUP: &str = "pull-request-load";
pub const JOB_SYNCING_PULL_REQUESTS: &str = "Syncing pull requests";
pub const JOB_RESTORING_PROVIDER_ACCOUNTS: &str = "Restoring provider accounts";
pub const PR_SAVE_AS_VIEW: &str = "Save as view";
pub const PR_FILTER_CHIP_UNSUPPORTED: &str = "Other filter conditions";
pub const PR_FILTER_CHIP_DRAFTS_EXCLUDED: &str = "Drafts excluded";
pub const PR_FILTER_NOT_EDITABLE: &str =
    "The current filter has conditions the builder cannot edit.";
pub const PR_UNKNOWN_AUTHOR: &str = "Unknown author";
pub const PR_FILTER_ALL: &str = "All";
pub const PR_FILTER_REVIEW: &str = "Needs my review";
pub const PR_FILTER_AUTHORED: &str = "My pull requests";
pub const PR_GROUP_REVIEW: &str = "Review requested";
pub const PR_GROUP_AUTHORED: &str = "Authored";
pub const PR_SHOW_ALL: &str = "Show all";
pub const PR_FILTER_EMPTY: &str = "No pull requests match this view";
pub const PR_NO_ACCOUNT: &str = "No provider account connected";
pub const PR_NO_ACCOUNT_DETAIL: &str =
    "Connect a GitHub, GitLab or Forgejo account to see your pull requests.";
pub const PR_OPEN_ACCOUNTS: &str = "Open accounts settings";
pub const PR_REFRESH: &str = "Sync";
pub const PR_VIEW_EMPTY: &str = "No pull requests yet";
pub const PR_DRAFT: &str = "Draft";
pub const PR_YOUR_REVIEW_REQUESTED: &str = "Your review requested";
pub const PR_CHANGE_SIZE_TOO_LARGE: &str = "Too large to size";
pub const PR_ACCOUNT_UNAVAILABLE: &str = "Account unavailable";
pub const PR_NOTICE_RECONNECT: &str = "Reconnect this account to see its pull requests.";
pub const PR_NOTICE_NEVER_SYNCED: &str = "Not synced yet.";
pub const PR_NOTICE_INCOMPLETE: &str = "Some pull requests could not be loaded.";
pub const PR_NOTICE_RATE_LIMITED_NO_RESET: &str =
    "Pull requests: rate limited by the provider, waiting to retry.";
pub const PR_NOTICE_REASON_AUTHENTICATION: &str = "The sign-in was rejected.";
pub const PR_NOTICE_REASON_OFFLINE: &str = "The provider could not be reached.";
pub const PR_NOTICE_REASON_OTHER: &str = "The provider refused or could not complete the sync.";
pub const PR_NOTICE_REASON_STALLED: &str = "The last sync did not finish; it will run again.";
pub const PR_NOTICE_REASON_INVALID_PAGE: &str =
    "The pull request list could not be read; a sync will retry.";
pub const PR_NOTICE_REASON_PAGE_LIMIT: &str = "More pull requests exist than this sync checked.";
pub const PR_NOTICE_DETAIL_SEPARATOR: &str = ": ";
pub const PR_NOTICE_TRUNCATED: &str = "More pull requests exist than are shown.";
pub const PR_NOTICE_TEAM_UNAVAILABLE: &str = "Team review requests could not be checked.";
pub const OFFLINE_READY: &str = "offline-ready";
pub const OFFLINE_REVIEW_SUBMITTING: &str = "review submitting";
pub const OFFLINE_LOAD_FAILED: &str = "Could not read offline pull request state";

pub fn offline_synced(ago: &str) -> String {
    format!("synced {ago}")
}

pub fn offline_queued(count: usize) -> String {
    format!("{count} queued")
}

pub fn offline_conflicts(count: usize) -> String {
    super::plural(count, "conflict", "conflicts")
}

pub const AGO_NOW: &str = "just now";
pub const AGO_MINUTES: &str = "m ago";
pub const AGO_HOURS: &str = "h ago";
pub const AGO_DAYS: &str = "d ago";

pub const SAVED_FILTER_SLUG: &str = "filter";
pub const SAVED_REJECTION_GROUP: &str = "saved-pull-request-rejection";
pub const SAVED_MATCH_UNAVAILABLE: &str = "Count unavailable";
pub const SAVED_VIEW_SLUG: &str = "view";
pub const SAVED_FILTER_TITLE: &str = "Save filter";
pub const SAVED_INCLUDE_DRAFTS: &str = "Include drafts";
pub const SAVED_CLEAR_FILTER: &str = "Clear filter";
pub const SAVED_SAVE_CURRENT: &str = "Save current";
pub const SAVED_EDIT_VIEW: &str = "Edit view";
pub const SAVED_NEW_VIEW: &str = "New view";
pub const SAVED_APPLY: &str = "Apply";
pub const SAVED_EDIT: &str = "Edit";
pub const SAVED_DELETE: &str = "Delete";
pub const SAVED_MORE_ACTIONS: &str = "More actions";
pub const SAVED_SAVE: &str = "Save";
pub const SAVED_PREVIEW: &str = "Preview matches";
pub const SAVED_NAME_LABEL: &str = "Name";
pub const SAVED_NAME_PLACEHOLDER: &str = "Name this entry";
pub const SAVED_RAW_LABEL: &str = "Query";
pub const SAVED_RAW_PLACEHOLDER: &str = "Query as JSON";
pub const SAVED_MODE_BUILDER: &str = "Builder";
pub const SAVED_MODE_RAW: &str = "Raw query";
pub const SAVED_MATCH_ALL: &str = "Match all";
pub const SAVED_MATCH_ANY: &str = "Match any";
pub const SAVED_ADD_CLAUSE: &str = "Add clause";
pub const SAVED_REMOVE_CLAUSE: &str = "Remove";
pub const SAVED_NEGATE: &str = "Not";
pub const SAVED_DRAFTS_HIDDEN: &str = "Drafts hidden";
pub const SAVED_DELETE_TITLE: &str = "Delete saved entry";
pub const SAVED_DELETE_WARNING: &str = "This cannot be undone.";
pub const SAVED_FIELD_STATE: &str = "State";
pub const SAVED_FIELD_TITLE: &str = "Title contains";
pub const SAVED_FIELD_REPO_PATTERN: &str = "Repository name contains";
pub const SAVED_FIELD_REPO_ID: &str = "Repository id";
pub const SAVED_FIELD_HEAD: &str = "Head commit";
pub const SAVED_FIELD_CI: &str = "CI status";
pub const SAVED_FIELD_CONFLICT: &str = "Has conflict";
pub const SAVED_FIELD_STACKED: &str = "Is stacked";
pub const SAVED_FIELD_DRAFT: &str = "Is draft";
pub const SAVED_FIELD_STACKED_ON_MINE: &str = "Stacked on my branches";
pub const SAVED_FIELD_REVIEWED_BY: &str = "Reviewed by";
pub const SAVED_FIELD_APPROVED_BY: &str = "Approved by";
pub const SAVED_FIELD_INVOLVES: &str = "Involves";
pub const SAVED_FIELD_BASE: &str = "Base branch";
pub const SAVED_FIELD_HEAD_BRANCH: &str = "Head branch";
pub const SAVED_FIELD_REVIEW: &str = "Review status";
pub const SAVED_FIELD_HAS_ASSIGNEE: &str = "Has assignee";
pub const SAVED_FIELD_HAS_LABEL: &str = "Has label";
pub const SAVED_FIELD_CREATED: &str = "Created";
pub const SAVED_FIELD_UPDATED: &str = "Updated";
pub const SAVED_FIELD_MERGED: &str = "Merged";
pub const SAVED_FIELD_CLOSED: &str = "Closed";
pub const SAVED_FIELD_COMMENTS: &str = "Comments";
pub const SAVED_DATE_PLACEHOLDER: &str = ">=2024-01-01 or 2024-01-01..2024-03-31";
pub const SAVED_COUNT_PLACEHOLDER: &str = ">=5 or 1..10";
pub const SAVED_VALUE_INVALID: &str = "This value does not fit the selected field.";
pub const SAVED_VALUE_PLACEHOLDER: &str = "Value";
pub const SAVED_STATE_PLACEHOLDER: &str = "open, merged, closed or locked";
pub const SAVED_BOOLEAN_PLACEHOLDER: &str = "true or false";
pub const SAVED_STATE_INVALID: &str = "State must be open, merged, closed or locked.";
pub const SAVED_BOOLEAN_INVALID: &str = "Value must be true or false.";
pub const SAVED_NO_CLAUSES: &str = "Add at least one clause.";
pub const SAVED_NAME_REQUIRED: &str = "Enter a name first.";
pub const SAVED_FIELD_MISSING: &str = "That field is no longer being edited";
pub const SAVED_CLAUSE_MISSING: &str = "That clause no longer exists";
pub const SAVED_VIEW_MISSING: &str = "The saved filter or view no longer exists.";
pub const SAVED_ORDER_UNREPRESENTABLE: &str = "Too many saved entries.";
pub const SAVED_NO_ACCOUNT_FOR_SAVE: &str = "No provider account to save the view under.";
pub const SAVED_LOAD_FAILED: &str = "Could not load saved filters and views";
pub const SAVED_SAVE_FAILED: &str = "Could not save";
pub const SAVED_DELETE_FAILED: &str = "Could not delete";
pub const SAVED_PREVIEW_FAILED: &str = "Could not count matching pull requests";
pub const SAVED_VIEW_UNRENDERABLE: &str = "A saved view cannot be shown";

pub fn saved_view_unrenderable(name: &str) -> String {
    format!("The saved view \"{name}\" cannot be written as a query")
}

pub const SAVED_INVALID: &str = "The saved filter or view is not valid";
pub const SAVED_RAW_HELP: &str = "Edit the complete saved view query.";
pub const SAVED_INVALID_CLAUSE: &str = "This condition is not supported.";

pub fn saved_unsupported_condition(field: &str) -> String {
    format!("The condition \"{field}\" is not supported.")
}

pub const SAVED_PREVIEW_REQUIRED: &str = "Preview the matches before saving.";
pub const SAVED_REPAIR_INVALID: &str = "Repair";
pub const SAVED_INVALID_CLAUSES_PENDING: &str = "Remove the unsupported conditions first.";
pub const SAVED_RAW_UNAVAILABLE: &str = "The saved query text is unavailable.";
pub const SAVED_NOT_REORDERABLE: &str = "Saved views cannot be reordered right now.";
pub const SAVED_MOVE_OUT_OF_RANGE: &str = "That view cannot move any further.";
pub const SAVED_REORDER_FAILED: &str = "Could not reorder saved views";
pub const JOB_REORDERING_VIEWS: &str = "Reordering saved views";
pub const JOB_LOADING_SAVED: &str = "Loading saved filters and views";
pub const JOB_LOADING_REPO_VIEWS: &str = "Loading the repository's saved views";
pub const JOB_SAVING_FILTER: &str = "Saving filter";
pub const JOB_SAVING_VIEW: &str = "Saving view";
pub const JOB_DELETING_SAVED: &str = "Deleting saved entry";
pub const JOB_PREVIEWING_VIEW: &str = "Counting matching pull requests";
pub fn saved_name_too_long(max: usize) -> String {
    format!("Name must be {max} characters or fewer.")
}
pub fn saved_match_count(matched: u32, truncated: bool) -> String {
    format!("{matched}{}", if truncated { "+" } else { "" })
}
pub fn saved_preview(matched: u32, truncated: bool) -> String {
    format!("{} matching", saved_match_count(matched, truncated))
}

const PR_SYNC_SKIPPED_REASON: &str = "because the provider sent data GitVane cannot store.";

pub fn pr_sync_skipped(count: usize) -> String {
    format!(
        "{} {PR_SYNC_SKIPPED_REASON}",
        super::plural(count, "pull request was skipped", "pull requests were skipped")
    )
}

fn pr_team_count(teams: usize) -> String {
    super::plural(teams, "team", "teams")
}

pub fn pr_notice_rate_limited_at(time: &str) -> String {
    format!("Pull requests: rate limited by the provider, retrying at {time}.")
}

pub fn pr_notice_team_current(teams: usize) -> String {
    format!("Team membership is current ({}).", pr_team_count(teams))
}

pub fn pr_notice_team_refreshed(teams: usize) -> String {
    format!("Team membership refreshed ({}).", pr_team_count(teams))
}

pub const PR_HOVERCARD_OPEN: &str = "Open pull request";
pub const PR_HOVERCARD_REVIEW: &str = "Review";

pub fn pr_badge_label(number: u64, title: &str) -> String {
    format!("Pull request #{number}: {title}")
}

pub fn pr_number(number: impl std::fmt::Display) -> String {
    format!("#{number}")
}

pub fn pr_file_count(count: i64) -> String {
    super::plural(count, "file changed", "files changed")
}

pub fn pr_additions(additions: i64) -> String {
    format!("+{additions}")
}

pub fn pr_deletions(deletions: i64) -> String {
    format!("−{deletions}")
}

pub fn pr_change_size(additions: i64, deletions: i64) -> String {
    format!("{} {}", pr_additions(additions), pr_deletions(deletions))
}

pub fn pr_sync_account(provider: &str, login: &str) -> String {
    format!("{provider} account {login}")
}

pub fn pr_sync_remote(account: &str, repository: &str) -> String {
    format!("{account}, {repository}")
}

pub fn pr_sync_failure_detail(account: &str, reason: &str) -> String {
    format!("{account}: {reason}")
}
pub fn saved_filter_rejected(name: &str) -> String {
    format!("Saved filter \"{name}\" is not supported")
}
pub fn saved_view_rejected(name: &str) -> String {
    format!("Saved view \"{name}\" is not supported")
}
pub fn pr_hidden_by_filter(count: usize) -> String {
    format!("{count} hidden by filter")
}

pub fn counted_filter_chip(label: &str, count: usize) -> String {
    format!("{label} {count}")
}

pub fn pr_filter_chip(label: &str) -> String {
    format!("{label} ×")
}

pub fn saved_chip_label(negated: bool, field: &str, value: &str) -> String {
    let prefix = if negated { "Not " } else { "" };
    format!("{prefix}{field}: {value}")
}
pub const PR_NAV_LOCAL: &str = "Local";
pub const PR_LOCAL_EMPTY: &str = "No local pull requests in the open repositories.";
pub const PR_LOCAL_LOAD_FAILED: &str = "Could not load local pull requests";

pub fn local_pull_requests_failed_in(repository: &str) -> String {
    format!("{PR_LOCAL_LOAD_FAILED} of {repository}")
}
pub const PR_LOCAL_REPOSITORY_CLOSED: &str =
    "The repository of this local pull request is no longer open";
pub const PR_ISSUE_OPEN_FAILED: &str = "Could not open this issue";
pub const PR_ISSUE_REPOSITORY_CLOSED: &str =
    "Open the repository of this pull request to see its issues";
pub const JOB_LOADING_LOCAL_PRS: &str = "Loading local pull requests";
pub const PR_LOCAL_PANEL_MISSING: &str = "The pull requests view is not available";

pub const PR_DEFER_ACTION: &str = "Defer";
pub const PR_START_STACK: &str = "Start stack";
pub const PR_START_STACK_UNAVAILABLE: &str =
    "A stack starts from an open pull request whose branch is known, in its repository";
pub const PR_START_STACK_REPOSITORY_CLOSED: &str =
    "Open the linked repository to start a stack from this pull request";
pub const PR_CLOCK_FAILED: &str = "Could not read the system clock";
pub const PR_DEFER_TITLE: &str = "Defer pull request";
pub const PR_DEFER_LABEL: &str = "Hide for (for example 3d, 12h, 90m, 1w)";
pub const PR_DEFER_PLACEHOLDER: &str = "3d";
pub const PR_DEFER_CONFIRM: &str = "Defer";
pub const PR_DEFER_FAILED: &str = "Could not defer the pull request";
pub const PR_UNDEFER_FAILED: &str = "Could not undo the deferral";
pub const PR_DEFER_LOAD_FAILED: &str = "Could not load deferred pull requests";
pub const JOB_DEFERRING_PULL_REQUEST: &str = "Deferring pull request";

pub fn pr_defer_prompt_subject(reference: &str) -> String {
    format!("{reference} stays out of the list until the time is up")
}

pub fn pr_deferred_pill(remaining: &str) -> String {
    format!("Deferred {remaining}")
}

pub fn pr_deferred_show(count: usize) -> String {
    format!("Deferred ({count})")
}

pub fn pr_deferred_hide(count: usize) -> String {
    format!("Hide deferred ({count})")
}

pub fn pr_sync_retry_at(reason: &str, time: &str) -> String {
    format!("{reason}; retry at {time}")
}
