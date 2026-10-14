CREATE TABLE agent_run_user_layers (
    session_id TEXT PRIMARY KEY REFERENCES microvm_sessions(session_id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64)
) STRICT;
