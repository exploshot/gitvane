CREATE TABLE agent_run_process_identity (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    attempt INTEGER NOT NULL CHECK (attempt > 0),
    fence INTEGER NOT NULL CHECK (fence > 0),
    identity_json TEXT,
    observed_exit INTEGER NOT NULL DEFAULT 0 CHECK (observed_exit IN (0, 1))
) STRICT;
