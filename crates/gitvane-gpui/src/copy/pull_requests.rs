pub const PR_CARD_TITLE: &str = "Pull requests";
pub const PR_LOADING: &str = "Loading pull requests…";
pub const PR_SYNCING: &str = "Syncing…";
pub const PR_UNAVAILABLE: &str = "Pull requests are unavailable right now.";
pub const PR_LOAD_FAILED: &str = "Could not load pull requests";
pub const PR_RESTORE_FAILED: &str = "Could not restore provider accounts";
pub const PR_SYNC_FAILED: &str = "Could not sync pull requests";
pub const PR_SYNC_ACCOUNT_UNKNOWN: &str = "A connected provider account";
pub const PR_SYNC_REASON_RATE_LIMITED: &str =
    "the provider rate limited the request and it will be retried";
pub const PR_SYNC_REASON_CREDENTIAL: &str =
    "the sign-in expired or lacks the needed scope; sign in again in Settings";
pub const PR_SYNC_REASON_NOT_FOUND: &str = "the repository was not found on the provider";
pub const PR_SYNC_REASON_TRANSPORT: &str =
    "the provider could not be reached or sent an unreadable response";
pub const PR_SYNC_REASON_REFUSED: &str =
    "the provider refused the request; check the account permissions";
pub const PR_SYNC_REASON_UNAVAILABLE: &str = "the provider is unavailable; try again later";
pub const PR_SYNC_REASON_REJECTED: &str = "the provider rejected the request";
pub const PR_SYNC_REASON_UNEXPECTED: &str = "the sync failed unexpectedly";
pub const PR_TARGET_LISTING_FAILED: &str = "Could not list pull request targets";
pub const PR_POLL_FAILED: &str = "Pull request updates are failing and will be retried";
pub const PR_POLL_GROUP: &str = "pull-request-updates";
pub const PR_OPEN_FAILED: &str = "Could not open the pull request in the browser";
pub const PR_FILTER_ALL: &str = "All";
pub const PR_FILTER_REVIEW: &str = "Review requested";
pub const PR_FILTER_AUTHORED: &str = "Authored";
pub const PR_GROUP_REVIEW: &str = "Review requested";
pub const PR_GROUP_AUTHORED: &str = "Authored";
pub const PR_GROUP_EMPTY: &str = "Nothing here.";
pub const PR_SHOW_ALL: &str = "Show all";
pub const PR_REFRESH: &str = "Sync";
pub const PR_DRAFT: &str = "Draft";
pub const PR_CHANGE_SIZE_TOO_LARGE: &str = "Too large to size";
pub const PR_APPROVED: &str = "Approved";
pub const PR_CHANGES_REQUESTED: &str = "Changes requested";
pub const PR_REVIEW_REQUIRED: &str = "Review required";
pub const PR_ACCOUNT_UNAVAILABLE: &str = "Account unavailable";
pub const PR_NOTICE_RECONNECT: &str = "Reconnect this account to see its pull requests.";
pub const PR_NOTICE_NEVER_SYNCED: &str = "Not synced yet.";
pub const PR_NOTICE_INCOMPLETE: &str = "Some pull requests could not be loaded.";
pub const PR_NOTICE_TRUNCATED: &str = "More pull requests exist than are shown.";
pub const PR_NOTICE_TEAM_UNAVAILABLE: &str = "Team review requests could not be checked.";
pub const AGO_NOW: &str = "just now";
pub const AGO_MINUTES: &str = "m ago";
pub const AGO_HOURS: &str = "h ago";
pub const AGO_DAYS: &str = "d ago";

pub fn pr_change_size(additions: i64, deletions: i64) -> String {
    format!("+{additions} −{deletions}")
}

pub fn pr_sync_account(provider: &str, login: &str) -> String {
    format!("{provider} account {login}")
}

pub fn pr_sync_failure_detail(account: &str, reason: &str) -> String {
    format!("{account}: {reason}")
}
