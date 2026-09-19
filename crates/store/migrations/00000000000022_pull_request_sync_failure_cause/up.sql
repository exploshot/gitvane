-- see NGG-481: provider failures need bounded machine and human diagnostics.
ALTER TABLE pull_request_sync_state ADD COLUMN failure_code TEXT;
ALTER TABLE pull_request_sync_state ADD COLUMN failure_status INTEGER;
ALTER TABLE pull_request_sync_state ADD COLUMN failure_message TEXT;

UPDATE pull_request_sync_state
SET failure_code = 'legacy_provider',
    failure_message = 'Provider request failed before diagnostics were available'
WHERE failure = 'provider';

ALTER TABLE pull_request_inbox_state ADD COLUMN failure_code TEXT;
ALTER TABLE pull_request_inbox_state ADD COLUMN failure_status INTEGER;
ALTER TABLE pull_request_inbox_state ADD COLUMN failure_message TEXT;

UPDATE pull_request_inbox_state
SET failure_code = 'legacy_provider',
    failure_message = 'Provider request failed before diagnostics were available'
WHERE failure = 'provider';
