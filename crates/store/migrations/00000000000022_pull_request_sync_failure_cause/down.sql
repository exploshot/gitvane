ALTER TABLE pull_request_inbox_state DROP COLUMN failure_message;
ALTER TABLE pull_request_inbox_state DROP COLUMN failure_status;
ALTER TABLE pull_request_inbox_state DROP COLUMN failure_code;

ALTER TABLE pull_request_sync_state DROP COLUMN failure_message;
ALTER TABLE pull_request_sync_state DROP COLUMN failure_status;
ALTER TABLE pull_request_sync_state DROP COLUMN failure_code;
