CREATE TABLE preview_sessions_previous (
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
    worktree_common_path TEXT,
    worktree_name TEXT,
    worktree_path TEXT,
    snapshot_path TEXT,
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;

INSERT INTO preview_sessions_previous
SELECT repository_identity, provider_repository_id, pull_request_id, revision,
       generation, CASE phase WHEN 'running' THEN 'starting' ELSE phase END,
       connection, failure, stop_reason, cleanup_error, worktree_common_path,
       worktree_name, worktree_path, snapshot_path
FROM preview_sessions;
DROP TABLE preview_sessions;
ALTER TABLE preview_sessions_previous RENAME TO preview_sessions;
