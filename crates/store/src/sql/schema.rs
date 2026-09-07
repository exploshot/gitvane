pub const SQL_FILE_NAME: &str = "app.sqlite3";

pub const REPOSITORY_TABLE: &str = "repository";
pub const WORKTREE_TABLE: &str = "worktree";
pub const PROVIDER_ACCOUNT_TABLE: &str = "provider_account";
pub const PROVIDER_REPOSITORY_TABLE: &str = "provider_repository";
pub const PULL_REQUEST_TABLE: &str = "pull_request";
pub const REVIEW_DRAFT_TABLE: &str = "review_draft";
pub const DRAFT_COMMENT_TABLE: &str = "draft_comment";
pub const SAVED_PR_VIEW_TABLE: &str = "saved_pr_view";

pub(crate) const SQL_CONNECTION_SUBJECT: &str = "sql_connection";
pub(crate) const SQL_MIGRATION_SUBJECT: &str = "sql_migration";
pub(crate) const SQL_WORKER_SUBJECT: &str = "sql_worker";
pub(crate) const SQL_RECORD_SUBJECT: &str = "sql_record";

pub(crate) const INITIAL_STATEMENTS: &[&str] = &[
    "CREATE TABLE repository (
        id TEXT PRIMARY KEY NOT NULL,
        canonical_git_dir TEXT NOT NULL UNIQUE,
        display_name TEXT NOT NULL,
        last_opened_at INTEGER NOT NULL,
        pinned_rank INTEGER
    ) STRICT",
    "CREATE TABLE worktree (
        id TEXT PRIMARY KEY NOT NULL,
        repository_id TEXT NOT NULL REFERENCES repository(id) ON DELETE RESTRICT,
        last_known_path TEXT NOT NULL,
        last_seen_at INTEGER NOT NULL,
        presence TEXT NOT NULL CHECK (presence IN ('present', 'missing'))
    ) STRICT",
    "CREATE TABLE provider_account (
        id TEXT PRIMARY KEY NOT NULL,
        provider_kind TEXT NOT NULL CHECK (provider_kind IN ('github', 'gitlab')),
        deployment TEXT NOT NULL CHECK (deployment IN ('cloud', 'self_hosted')),
        host TEXT NOT NULL,
        remote_account_id TEXT NOT NULL,
        credential_reference TEXT NOT NULL,
        UNIQUE (provider_kind, host, remote_account_id)
    ) STRICT",
    "CREATE TABLE provider_repository (
        id TEXT PRIMARY KEY NOT NULL,
        provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE RESTRICT,
        remote_repository_id TEXT NOT NULL,
        display_name TEXT NOT NULL,
        UNIQUE (provider_account_id, remote_repository_id)
    ) STRICT",
    "CREATE TABLE pull_request (
        id TEXT PRIMARY KEY NOT NULL,
        provider_repository_id TEXT NOT NULL REFERENCES provider_repository(id) ON DELETE RESTRICT,
        remote_pull_request_id TEXT NOT NULL,
        number INTEGER NOT NULL,
        title TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('open', 'merged', 'closed', 'locked')),
        head_oid TEXT NOT NULL,
        fetched_at INTEGER NOT NULL,
        UNIQUE (provider_repository_id, remote_pull_request_id)
    ) STRICT",
    "CREATE TABLE review_draft (
        id TEXT PRIMARY KEY NOT NULL,
        pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE RESTRICT,
        local_repository_id TEXT NOT NULL REFERENCES repository(id) ON DELETE RESTRICT,
        worktree_id TEXT REFERENCES worktree(id) ON DELETE SET NULL,
        base_oid TEXT NOT NULL,
        head_oid TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('drafting', 'submitting', 'submitted')),
        verdict TEXT NOT NULL CHECK (
            verdict IN ('approved', 'changes_requested', 'commented', 'pending', 'dismissed')
        ),
        body TEXT NOT NULL,
        updated_at INTEGER NOT NULL
    ) STRICT",
    "CREATE TABLE draft_comment (
        id TEXT PRIMARY KEY NOT NULL,
        review_draft_id TEXT NOT NULL REFERENCES review_draft(id) ON DELETE CASCADE,
        path TEXT NOT NULL,
        side TEXT NOT NULL CHECK (side IN ('original', 'modified')),
        line_start INTEGER NOT NULL,
        line_end INTEGER NOT NULL,
        context_hash TEXT NOT NULL,
        body TEXT NOT NULL,
        anchor_head_oid TEXT NOT NULL,
        anchor_state TEXT NOT NULL CHECK (anchor_state IN ('fresh', 'stale')),
        updated_at INTEGER NOT NULL,
        CHECK (line_start <= line_end)
    ) STRICT",
    "CREATE TABLE saved_pr_view (
        id TEXT PRIMARY KEY NOT NULL,
        name TEXT NOT NULL UNIQUE,
        validated_filter_json TEXT NOT NULL,
        sort_order INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    ) STRICT",
    "CREATE INDEX repository_last_opened_at ON repository(last_opened_at)",
    "CREATE INDEX worktree_repository_id ON worktree(repository_id)",
    "CREATE INDEX pull_request_provider_repository_state
        ON pull_request(provider_repository_id, state)",
    "CREATE INDEX review_draft_state_updated_at ON review_draft(state, updated_at)",
    "CREATE INDEX review_draft_pull_request_id ON review_draft(pull_request_id)",
    "CREATE INDEX draft_comment_review_draft_id ON draft_comment(review_draft_id)",
];
