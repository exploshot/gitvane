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

CREATE INDEX local_agent_review_reports_scope
    ON local_agent_review_reports(repository_identity, local_pull_request_id, created_at_ms);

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

CREATE INDEX local_agent_review_suggestions_run
    ON local_agent_review_suggestions(run_id);
