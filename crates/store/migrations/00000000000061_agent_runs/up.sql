CREATE TABLE agent_runs (
    run_id TEXT PRIMARY KEY,
    run_group_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    worktree_id TEXT UNIQUE,
    worktree_path TEXT,
    worktree_admin_identity TEXT,
    kind TEXT NOT NULL,
    task_ref TEXT NOT NULL,
    state TEXT NOT NULL,
    required_isolation TEXT NOT NULL,
    actual_isolation TEXT,
    attempt INTEGER NOT NULL CHECK (attempt >= 0),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    lease_id TEXT,
    lease_fence INTEGER,
    owner_instance_id TEXT,
    disposition TEXT NOT NULL,
    failure_code TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    ended_at_ms INTEGER,
    CHECK ((worktree_id IS NULL) = (worktree_path IS NULL)),
    CHECK ((worktree_id IS NULL) = (worktree_admin_identity IS NULL)),
    CHECK ((lease_id IS NULL) = (lease_fence IS NULL))
) STRICT;

CREATE TABLE agent_run_steps (
    event_sequence INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    attempt INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    run_state TEXT NOT NULL,
    kind TEXT NOT NULL,
    state TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER,
    failure_code TEXT,
    UNIQUE (run_id, sequence)
) STRICT;

CREATE INDEX agent_runs_repository_order
    ON agent_runs(repository_id, created_at_ms DESC, run_id DESC);
CREATE INDEX agent_runs_reconcile
    ON agent_runs(state, updated_at_ms);
CREATE INDEX agent_runs_group
    ON agent_runs(run_group_id, created_at_ms DESC, run_id DESC);
