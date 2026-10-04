CREATE TABLE microvm_sessions (
    session_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id),
    run_fence INTEGER NOT NULL CHECK (run_fence >= 0),
    architecture TEXT NOT NULL CHECK (architecture IN ('aarch64', 'x86_64')),
    isolation_class TEXT NOT NULL CHECK (isolation_class = 'microVm'),
    state TEXT NOT NULL CHECK (state IN ('preparing', 'booting', 'ready', 'stopping', 'stopped', 'failed')),
    guest_digest TEXT NOT NULL CHECK (length(guest_digest) = 64),
    sidecar_digest TEXT CHECK (sidecar_digest IS NULL OR length(sidecar_digest) = 64),
    process_identity TEXT NOT NULL,
    scratch_path TEXT NOT NULL,
    worktree_identity TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
) STRICT;

CREATE INDEX microvm_sessions_run_id ON microvm_sessions(run_id);
CREATE INDEX microvm_sessions_unsettled ON microvm_sessions(state, updated_at_ms);

CREATE TABLE microvm_residue (
    session_id TEXT NOT NULL REFERENCES microvm_sessions(session_id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    identifier TEXT NOT NULL,
    observed_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, kind, identifier)
) STRICT;
