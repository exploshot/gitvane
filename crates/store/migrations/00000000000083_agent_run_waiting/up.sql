ALTER TABLE agent_runs ADD COLUMN waiting_reset_at_ms INTEGER;
ALTER TABLE agent_runs ADD COLUMN resume_session_id TEXT;
