CREATE TABLE preview_settings (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL CHECK (length(revision) = 40),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    proposal_json TEXT NOT NULL,
    local_authorization_json TEXT,
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;

CREATE TABLE preview_sessions (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL CHECK (length(revision) = 40),
    generation INTEGER NOT NULL CHECK (generation > 0),
    phase TEXT NOT NULL CHECK (phase IN ('preparing', 'installing', 'starting', 'ready', 'failed', 'stopping', 'stopped')),
    connection TEXT NOT NULL CHECK (connection IN ('connected', 'reconnecting', 'disconnected')),
    failure TEXT,
    stop_reason TEXT,
    cleanup_error INTEGER NOT NULL CHECK (cleanup_error IN (0, 1)),
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;
