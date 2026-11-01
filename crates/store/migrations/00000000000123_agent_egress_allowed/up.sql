CREATE TABLE agent_egress_allowed (
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    host TEXT NOT NULL,
    status INTEGER NOT NULL CHECK (status >= 100 AND status <= 599),
    elapsed_ms INTEGER NOT NULL CHECK (elapsed_ms >= 0),
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms >= 0),
    PRIMARY KEY (run_id, sequence)
) STRICT;

CREATE TABLE agent_egress_allowed_overflow (
    run_id TEXT NOT NULL PRIMARY KEY REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    count INTEGER NOT NULL CHECK (count > 0)
) STRICT;
