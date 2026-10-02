-- see NGG-329: inbox membership is cache data per account and bucket; a
-- complete sweep drops entries older than its generation.
CREATE TABLE pull_request_inbox_entry (
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    bucket TEXT NOT NULL CHECK (bucket IN ('authored', 'review_requested')),
    pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE CASCADE,
    is_draft INTEGER NOT NULL CHECK (is_draft IN (0, 1)),
    sweep_generation INTEGER NOT NULL CHECK (sweep_generation > 0),
    PRIMARY KEY (provider_account_id, bucket, pull_request_id)
) STRICT;

CREATE INDEX pull_request_inbox_entry_pull_request ON pull_request_inbox_entry(pull_request_id);

CREATE TABLE pull_request_inbox_state (
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    bucket TEXT NOT NULL CHECK (bucket IN ('authored', 'review_requested')),
    sweep_generation INTEGER NOT NULL CHECK (sweep_generation > 0),
    status TEXT NOT NULL CHECK (status IN ('partial', 'complete', 'truncated', 'failed')),
    failure TEXT CHECK (
        failure IS NULL OR failure IN (
            'offline',
            'authentication',
            'rate_limited',
            'provider',
            'invalid_page',
            'page_cap'
        )
    ),
    last_attempt_at INTEGER NOT NULL,
    last_complete_at INTEGER,
    PRIMARY KEY (provider_account_id, bucket),
    CHECK ((status = 'failed') = (failure IS NOT NULL))
) STRICT;

-- see NGG-329: saved and last-used inbox filters are durable user state.
CREATE TABLE saved_pr_inbox_filter (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    validated_filter_json TEXT,
    include_drafts INTEGER NOT NULL CHECK (include_drafts IN (0, 1)),
    sort_order INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE pr_inbox_last_used_filter (
    slot INTEGER PRIMARY KEY NOT NULL CHECK (slot = 1),
    bucket TEXT NOT NULL CHECK (bucket IN ('authored', 'review_requested')),
    validated_filter_json TEXT,
    include_drafts INTEGER NOT NULL CHECK (include_drafts IN (0, 1)),
    saved_filter_id TEXT REFERENCES saved_pr_inbox_filter(id) ON DELETE SET NULL,
    updated_at INTEGER NOT NULL
) STRICT;

-- see NGG-336: latest validator per (account scope, request key); no history.
CREATE TABLE conditional_request_validator (
    account_scope TEXT NOT NULL,
    request_key TEXT NOT NULL,
    etag TEXT,
    last_modified TEXT,
    stored_at INTEGER NOT NULL,
    PRIMARY KEY (account_scope, request_key),
    CHECK (etag IS NOT NULL OR last_modified IS NOT NULL)
) STRICT;
