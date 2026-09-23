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

CREATE INDEX local_check_runs_latest
ON local_check_runs (repository_identity, local_pull_request_id, head_oid, started_at DESC);
