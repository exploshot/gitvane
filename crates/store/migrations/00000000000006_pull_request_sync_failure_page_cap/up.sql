CREATE TABLE pull_request_sync_state_new (
    provider_repository_id TEXT PRIMARY KEY NOT NULL REFERENCES provider_repository(id) ON DELETE RESTRICT,
    generation INTEGER NOT NULL CHECK (generation > 0),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    status TEXT NOT NULL CHECK (status IN ('partial', 'complete', 'failed')),
    next_cursor TEXT,
    last_attempt_at INTEGER NOT NULL CHECK (last_attempt_at >= 0),
    last_page_at INTEGER CHECK (last_page_at IS NULL OR last_page_at >= 0),
    last_complete_at INTEGER CHECK (last_complete_at IS NULL OR last_complete_at >= 0),
    failure TEXT CHECK (failure IS NULL OR failure IN ('offline', 'authentication', 'rate_limited', 'provider', 'invalid_page', 'page_cap'))
) STRICT;

UPDATE pull_request_sync_state SET failure = 'offline' WHERE failure = 'interrupted';

INSERT INTO pull_request_sync_state_new (
    provider_repository_id,
    generation,
    revision,
    status,
    next_cursor,
    last_attempt_at,
    last_page_at,
    last_complete_at,
    failure
)
SELECT
    provider_repository_id,
    generation,
    revision,
    status,
    next_cursor,
    last_attempt_at,
    last_page_at,
    last_complete_at,
    failure
FROM pull_request_sync_state;

DROP TABLE pull_request_sync_state;

ALTER TABLE pull_request_sync_state_new RENAME TO pull_request_sync_state;
