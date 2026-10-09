ALTER TABLE preview_sessions ADD COLUMN owner_process_identity TEXT;
ALTER TABLE preview_sessions ADD COLUMN session_id TEXT;
ALTER TABLE preview_sessions ADD COLUMN logs BLOB NOT NULL DEFAULT X'';
ALTER TABLE preview_sessions ADD COLUMN dropped_log_bytes INTEGER NOT NULL DEFAULT 0;
CREATE INDEX preview_sessions_session_id ON preview_sessions(session_id);
ALTER TABLE preview_vm_ownership ADD COLUMN owner_process_identity TEXT;
