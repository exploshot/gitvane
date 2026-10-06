CREATE TABLE bus_principals (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('agent_run', 'agent_session', 'human', 'review_thread')),
    run_id TEXT REFERENCES agent_runs(run_id),
    session_id TEXT,
    repository_id TEXT,
    owner_instance TEXT,
    owner_fence INTEGER NOT NULL DEFAULT 0 CHECK (owner_fence >= 0),
    created_at_ms INTEGER NOT NULL,
    retired_at_ms INTEGER,
    CHECK (retired_at_ms IS NULL OR retired_at_ms >= created_at_ms)
);

CREATE INDEX bus_principals_run ON bus_principals(run_id);
