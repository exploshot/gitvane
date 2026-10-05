CREATE TABLE agent_run_unread_output (
    run_id TEXT PRIMARY KEY REFERENCES agent_runs(run_id) ON DELETE CASCADE
) STRICT;
