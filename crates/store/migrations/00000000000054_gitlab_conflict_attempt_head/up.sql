ALTER TABLE pull_request ADD COLUMN conflict_attempt_head_oid TEXT;
ALTER TABLE pull_request ADD COLUMN conflict_retry_after INTEGER;
