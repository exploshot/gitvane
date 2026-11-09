CREATE TABLE recent_repository_import (
    profile TEXT PRIMARY KEY NOT NULL
) STRICT;

CREATE TABLE recent_repository (
    profile TEXT NOT NULL,
    path TEXT NOT NULL,
    opened_at INTEGER NOT NULL CHECK (opened_at >= 0),
    PRIMARY KEY (profile, path)
) STRICT;

CREATE TABLE local_check_runs (
    repository_identity TEXT NOT NULL,
    local_pull_request_id TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    finished_at INTEGER NOT NULL,
    run_json TEXT NOT NULL,
    PRIMARY KEY (repository_identity, local_pull_request_id, head_oid, started_at),
    CHECK (length(repository_identity) BETWEEN 1 AND 4096),
    CHECK (length(local_pull_request_id) BETWEEN 1 AND 64),
    CHECK (length(head_oid) = 40),
    CHECK (started_at >= 0),
    CHECK (finished_at >= started_at),
    CHECK (length(run_json) BETWEEN 2 AND 12824576)
) STRICT;

CREATE TABLE local_check_definitions (
    repository_identity TEXT NOT NULL,
    name TEXT NOT NULL,
    program TEXT NOT NULL,
    args_json TEXT NOT NULL,
    timeout_secs INTEGER NOT NULL,
    PRIMARY KEY (repository_identity, name),
    CHECK (length(repository_identity) BETWEEN 1 AND 4096),
    CHECK (length(name) BETWEEN 1 AND 128),
    CHECK (length(program) BETWEEN 1 AND 256),
    CHECK (length(args_json) BETWEEN 2 AND 1573057),
    CHECK (timeout_secs BETWEEN 1 AND 3600)
) STRICT;

CREATE TABLE conditional_request_validator (
    account_scope TEXT NOT NULL,
    request_key TEXT NOT NULL,
    etag TEXT,
    last_modified TEXT,
    stored_at INTEGER NOT NULL,
    PRIMARY KEY (account_scope, request_key),
    CHECK (etag IS NOT NULL OR last_modified IS NOT NULL)
) STRICT;

CREATE TABLE advisory_corpus_pointer (
    singleton INTEGER NOT NULL,
    corpus_path TEXT NOT NULL,
    advisory_source TEXT NOT NULL CHECK (advisory_source IN ('osvBulkExport')),
    bundle_revision_sha256 TEXT,
    fetched_at INTEGER,
    freshness TEXT NOT NULL CHECK (freshness IN ('fresh', 'stale', 'absent', 'invalid')),
    occupied_bytes INTEGER NOT NULL CHECK (occupied_bytes >= 0),
    budget_bytes INTEGER NOT NULL CHECK (budget_bytes BETWEEN 67108864 AND 8589934592),
    record_count INTEGER NOT NULL CHECK (record_count >= 0),
    PRIMARY KEY (singleton),
    CHECK (singleton = 1),
    CHECK (length(corpus_path) BETWEEN 1 AND 4096),
    CHECK (bundle_revision_sha256 IS NULL OR length(bundle_revision_sha256) = 64),
    CHECK (fetched_at IS NULL OR fetched_at >= 0),
    CHECK (occupied_bytes <= budget_bytes)
) STRICT;

CREATE INDEX local_check_runs_latest
ON local_check_runs (repository_identity, local_pull_request_id, head_oid, started_at DESC);
