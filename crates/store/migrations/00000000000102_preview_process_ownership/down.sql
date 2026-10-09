DROP INDEX preview_sessions_session_id;
ALTER TABLE preview_vm_ownership DROP COLUMN owner_process_identity;
ALTER TABLE preview_sessions DROP COLUMN dropped_log_bytes;
ALTER TABLE preview_sessions DROP COLUMN logs;
ALTER TABLE preview_sessions DROP COLUMN session_id;
ALTER TABLE preview_sessions DROP COLUMN owner_process_identity;
