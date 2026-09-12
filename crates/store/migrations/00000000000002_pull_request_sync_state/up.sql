CREATE TABLE pull_request_sync_state (
    provider_repository_id TEXT PRIMARY KEY NOT NULL REFERENCES provider_repository(id) ON DELETE RESTRICT,
    generation INTEGER NOT NULL CHECK (generation > 0),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    status TEXT NOT NULL CHECK (status IN ('partial', 'complete', 'failed')),
    next_cursor TEXT,
    last_attempt_at INTEGER NOT NULL CHECK (last_attempt_at >= 0),
    last_page_at INTEGER CHECK (last_page_at IS NULL OR last_page_at >= 0),
    last_complete_at INTEGER CHECK (last_complete_at IS NULL OR last_complete_at >= 0),
    failure TEXT CHECK (failure IS NULL OR failure IN ('offline', 'authentication', 'rate_limited', 'provider', 'invalid_page', 'interrupted'))
) STRICT;
