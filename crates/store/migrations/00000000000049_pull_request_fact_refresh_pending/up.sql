ALTER TABLE pull_request_sync_state ADD COLUMN fact_refresh_pending BOOLEAN NOT NULL DEFAULT 0;
