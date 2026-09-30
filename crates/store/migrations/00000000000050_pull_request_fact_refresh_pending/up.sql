ALTER TABLE pull_request_sync_state ADD COLUMN fact_refresh_pending INTEGER NOT NULL DEFAULT 0;
