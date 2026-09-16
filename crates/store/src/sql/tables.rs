pub const SQL_RECORD_SUBJECT: &str = "sql_record";
pub const SQL_DATABASE_SUBJECT: &str = "sql_database";
pub const REPOSITORY_TABLE: &str = "repository";
pub const WORKTREE_TABLE: &str = "worktree";
pub const PROVIDER_ACCOUNT_TABLE: &str = "provider_account";
pub const PROVIDER_REPOSITORY_TABLE: &str = "provider_repository";
pub const REPOSITORY_PROVIDER_LINK_TABLE: &str = "repository_provider_link";
pub const PULL_REQUEST_TABLE: &str = "pull_request";
pub const PULL_REQUEST_REVIEWER_TABLE: &str = "pull_request_reviewer";
pub const PULL_REQUEST_SYNC_STATE_TABLE: &str = "pull_request_sync_state";
pub const REVIEW_DRAFT_TABLE: &str = "review_draft";
pub const DRAFT_COMMENT_TABLE: &str = "draft_comment";
pub const SAVED_PR_VIEW_TABLE: &str = "saved_pr_view";
pub const SAVED_PR_VIEW_PRESET_SEED_TABLE: &str = "saved_pr_view_preset_seed";
pub const PULL_REQUEST_INBOX_ENTRY_TABLE: &str = "pull_request_inbox_entry";
pub const PULL_REQUEST_INBOX_STATE_TABLE: &str = "pull_request_inbox_state";
pub const SAVED_PR_INBOX_FILTER_TABLE: &str = "saved_pr_inbox_filter";
pub const PR_INBOX_LAST_USED_FILTER_TABLE: &str = "pr_inbox_last_used_filter";
pub const CONDITIONAL_REQUEST_VALIDATOR_TABLE: &str = "conditional_request_validator";
pub const PROVIDER_ACCOUNT_TEAM_TABLE: &str = "provider_account_team";
pub const PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE: &str = "provider_account_team_refresh";
pub const SQL_TABLE_NAMES: [&str; 19] = [
    REPOSITORY_TABLE,
    WORKTREE_TABLE,
    PROVIDER_ACCOUNT_TABLE,
    PROVIDER_REPOSITORY_TABLE,
    REPOSITORY_PROVIDER_LINK_TABLE,
    PULL_REQUEST_TABLE,
    PULL_REQUEST_REVIEWER_TABLE,
    PULL_REQUEST_SYNC_STATE_TABLE,
    REVIEW_DRAFT_TABLE,
    DRAFT_COMMENT_TABLE,
    SAVED_PR_VIEW_TABLE,
    SAVED_PR_VIEW_PRESET_SEED_TABLE,
    PULL_REQUEST_INBOX_ENTRY_TABLE,
    PULL_REQUEST_INBOX_STATE_TABLE,
    SAVED_PR_INBOX_FILTER_TABLE,
    PR_INBOX_LAST_USED_FILTER_TABLE,
    CONDITIONAL_REQUEST_VALIDATOR_TABLE,
    PROVIDER_ACCOUNT_TEAM_TABLE,
    PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
];
