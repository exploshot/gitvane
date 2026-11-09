CREATE TABLE local_task_launch_profile (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    version INTEGER NOT NULL CHECK (version = 1),
    payload BLOB NOT NULL
);

CREATE TABLE conflict_agent_drafts (
    run_id TEXT PRIMARY KEY NOT NULL,
    repository_identity TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    bundle_json TEXT NOT NULL,
    proposal_json TEXT,
    state TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'discarded'))
) STRICT;

CREATE TABLE saved_pr_inbox_filter (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    validated_filter_json TEXT,
    include_drafts INTEGER NOT NULL CHECK (include_drafts IN (0, 1)),
    sort_order INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE pr_inbox_last_used_filter (
    slot INTEGER PRIMARY KEY NOT NULL CHECK (slot = 1),
    bucket TEXT NOT NULL CHECK (bucket IN ('authored', 'review_requested')),
    validated_filter_json TEXT,
    include_drafts INTEGER NOT NULL CHECK (include_drafts IN (0, 1)),
    saved_filter_id TEXT REFERENCES saved_pr_inbox_filter(id) ON DELETE SET NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE local_agent_review_reports (
    run_id TEXT PRIMARY KEY NOT NULL,
    repository_identity TEXT NOT NULL,
    local_pull_request_id TEXT NOT NULL,
    source_revision_oid TEXT NOT NULL,
    dependency_audit TEXT NOT NULL,
    api_audit TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE local_agent_review_suggestions (
    id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT NOT NULL REFERENCES local_agent_review_reports(run_id) ON DELETE CASCADE,
    file_path TEXT NOT NULL,
    side TEXT NOT NULL CHECK (side IN ('old', 'new')),
    line INTEGER NOT NULL CHECK (line > 0),
    body TEXT NOT NULL,
    replacement TEXT,
    state TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'rejected', 'stale'))
) STRICT;

CREATE TABLE "local_pull_request_projection" (
    generation INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    repository_identity TEXT NOT NULL,
    local_pull_request_id TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('open', 'closed')),
    base_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    revision_oid TEXT NOT NULL,
    projected_at INTEGER NOT NULL,
    UNIQUE (repository_identity, local_pull_request_id),
    CHECK (length(repository_identity) BETWEEN 1 AND 4096),
    CHECK (length(local_pull_request_id) BETWEEN 1 AND 4096),
    CHECK (length(title) BETWEEN 1 AND 65536),
    CHECK (length(base_oid) BETWEEN 1 AND 4096),
    CHECK (length(head_oid) BETWEEN 1 AND 4096),
    CHECK (length(revision_oid) BETWEEN 1 AND 4096)
) STRICT;

CREATE INDEX conflict_agent_drafts_scope
    ON conflict_agent_drafts(repository_identity, operation_id, branch_name, state);

CREATE INDEX local_agent_review_reports_scope
    ON local_agent_review_reports(repository_identity, local_pull_request_id, created_at_ms);

CREATE INDEX local_agent_review_suggestions_run
    ON local_agent_review_suggestions(run_id);
