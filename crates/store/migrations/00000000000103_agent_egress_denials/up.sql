CREATE TABLE agent_egress_denials (
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port >= 0 AND port <= 65535),
    reason TEXT NOT NULL,
    count INTEGER NOT NULL CHECK (count > 0),
    first_seen_at_ms INTEGER NOT NULL,
    last_seen_at_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, host, port, reason)
) STRICT;

CREATE TABLE agent_egress_denial_overflow (
    run_id TEXT NOT NULL PRIMARY KEY REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    count INTEGER NOT NULL CHECK (count > 0)
) STRICT;
