CREATE TABLE agent_artifacts (
    id TEXT NOT NULL PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    step_sequence INTEGER,
    kind TEXT NOT NULL,
    relative_path TEXT NOT NULL UNIQUE,
    sha256_hex TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER,
    FOREIGN KEY (run_id, step_sequence) REFERENCES agent_run_steps(run_id, sequence)
) STRICT;

CREATE INDEX agent_artifacts_run ON agent_artifacts(run_id, id);
