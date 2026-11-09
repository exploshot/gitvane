CREATE TABLE preview_settings (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL CHECK (length(revision) = 40),
    schema_version INTEGER NOT NULL CHECK (schema_version = 1),
    proposal_json TEXT NOT NULL,
    local_authorization_json TEXT,
    proposal_layers_json TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;

CREATE TABLE preview_sessions (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL CHECK (length(revision) = 40),
    generation INTEGER NOT NULL CHECK (generation > 0),
    phase TEXT NOT NULL CHECK (phase IN ('preparing', 'installing', 'starting', 'running', 'ready', 'failed', 'stopping', 'stopped')),
    connection TEXT NOT NULL CHECK (connection IN ('connected', 'reconnecting', 'disconnected')),
    failure TEXT,
    stop_reason TEXT,
    cleanup_error INTEGER NOT NULL CHECK (cleanup_error IN (0, 1)),
    worktree_common_path TEXT,
    worktree_name TEXT,
    worktree_path TEXT,
    snapshot_path TEXT,
    owner_process_identity TEXT,
    session_id TEXT,
    logs BLOB NOT NULL DEFAULT X'',
    dropped_log_bytes INTEGER NOT NULL DEFAULT 0,
    stop_requested INTEGER NOT NULL DEFAULT 0,
    endpoint TEXT,
    repository_path TEXT,
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;

CREATE INDEX preview_sessions_session_id ON preview_sessions(session_id);

CREATE TABLE preview_vm_ownership (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    session_id TEXT NOT NULL,
    share_path TEXT NOT NULL,
    scratch_path TEXT NOT NULL,
    owner_process_identity TEXT,
    guest_liveness_json TEXT NOT NULL DEFAULT '"unknown"',
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;

CREATE TABLE preview_mapping (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    source_prefix TEXT NOT NULL,
    adapter_json TEXT NOT NULL,
    changed_paths_json TEXT NOT NULL,
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;
