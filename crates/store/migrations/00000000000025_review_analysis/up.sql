CREATE TABLE pull_request_review_comparison (
    pull_request_id TEXT PRIMARY KEY NOT NULL REFERENCES pull_request(id) ON DELETE CASCADE,
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    provider_repository_id TEXT NOT NULL REFERENCES provider_repository(id) ON DELETE CASCADE,
    target_provider_repository_id TEXT NOT NULL,
    target_ref TEXT NOT NULL,
    target_tip_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    effective_base_oid TEXT NOT NULL,
    reconciliation_digest TEXT NOT NULL,
    candidate_metadata TEXT NOT NULL,
    captured_at INTEGER NOT NULL,
    CHECK (length(target_ref) BETWEEN 1 AND 512),
    CHECK (length(reconciliation_digest) = 64)
) STRICT;

CREATE TABLE review_analysis (
    id TEXT PRIMARY KEY NOT NULL,
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    provider_repository_id TEXT NOT NULL REFERENCES provider_repository(id) ON DELETE CASCADE,
    pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE CASCADE,
    effective_base_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    schema_version TEXT NOT NULL,
    is_valid INTEGER NOT NULL CHECK (is_valid IN (0, 1)),
    payload BLOB NOT NULL,
    payload_bytes INTEGER NOT NULL CHECK (payload_bytes BETWEEN 0 AND 16777216),
    reconciliation_digest TEXT NOT NULL,
    candidate_metadata TEXT NOT NULL,
    saved_at INTEGER NOT NULL,
    invalidated_at INTEGER,
    UNIQUE (provider_account_id, provider_repository_id, pull_request_id, effective_base_oid, head_oid),
    CHECK (length(reconciliation_digest) = 64),
    CHECK (length(payload) = payload_bytes),
    CHECK ((is_valid = 1 AND invalidated_at IS NULL) OR (is_valid = 0 AND invalidated_at IS NOT NULL))
) STRICT;

CREATE INDEX review_analysis_current_lookup ON review_analysis (
    provider_account_id, provider_repository_id, pull_request_id, effective_base_oid, head_oid, is_valid
);

CREATE INDEX review_analysis_invalid_head_pruning ON review_analysis (
    pull_request_id, is_valid, invalidated_at
);

CREATE TABLE review_analysis_node_expansion (
    id INTEGER PRIMARY KEY NOT NULL,
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE,
    node_kind TEXT NOT NULL CHECK (node_kind IN ('file', 'section')),
    file_id TEXT NOT NULL,
    section_id TEXT,
    CHECK (
        (node_kind = 'file' AND section_id IS NULL)
        OR (node_kind = 'section' AND section_id IS NOT NULL)
    )
) STRICT;

CREATE UNIQUE INDEX review_analysis_node_expansion_shape ON review_analysis_node_expansion (
    review_analysis_id, node_kind, file_id, COALESCE(section_id, '')
);

CREATE TABLE review_analysis_settings (
    provider_account_id TEXT PRIMARY KEY NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    density TEXT NOT NULL CHECK (density IN ('0.1x', '1x', '10x'))
) STRICT;

CREATE TABLE review_analysis_configured_teammate (
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    login TEXT NOT NULL,
    PRIMARY KEY (provider_account_id, login),
    CHECK (length(login) BETWEEN 1 AND 256),
    CHECK (login = lower(login))
) STRICT;
