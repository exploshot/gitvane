-- see NGG-178: budget_bytes bounds mirror shared_types::{MIN,MAX}_ADVISORY_CORPUS_BYTES
-- so the SQL layer cannot accept a budget the Rust contract already refuses.
CREATE TABLE advisory_corpus_pointer (
    singleton INTEGER NOT NULL,
    corpus_path TEXT NOT NULL,
    advisory_source TEXT NOT NULL CHECK (advisory_source IN ('osvBulkExport')),
    bundle_revision_sha256 TEXT,
    fetched_at INTEGER,
    freshness TEXT NOT NULL CHECK (freshness IN ('fresh', 'stale', 'absent', 'invalid')),
    occupied_bytes INTEGER NOT NULL CHECK (occupied_bytes >= 0),
    budget_bytes INTEGER NOT NULL CHECK (budget_bytes BETWEEN 67108864 AND 8589934592),
    record_count INTEGER NOT NULL CHECK (record_count >= 0),
    PRIMARY KEY (singleton),
    CHECK (singleton = 1),
    CHECK (length(corpus_path) BETWEEN 1 AND 4096),
    CHECK (bundle_revision_sha256 IS NULL OR length(bundle_revision_sha256) = 64),
    CHECK (fetched_at IS NULL OR fetched_at >= 0),
    CHECK (occupied_bytes <= budget_bytes)
) STRICT;

CREATE TABLE dependency_analysis_provenance (
    repository_identity TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    ecosystem TEXT NOT NULL CHECK (ecosystem IN ('npm', 'cratesIo')),
    schema_version INTEGER NOT NULL CHECK (schema_version >= 1),
    advisory_source TEXT NOT NULL CHECK (advisory_source IN ('osvBulkExport')),
    bundle_revision_sha256 TEXT,
    fetched_at INTEGER,
    freshness TEXT NOT NULL CHECK (freshness IN ('fresh', 'stale', 'absent', 'invalid')),
    analyzed_at INTEGER NOT NULL CHECK (analyzed_at >= 0),
    PRIMARY KEY (repository_identity, head_oid, ecosystem),
    CHECK (length(repository_identity) BETWEEN 1 AND 4096),
    CHECK (length(head_oid) BETWEEN 1 AND 4096),
    CHECK (bundle_revision_sha256 IS NULL OR length(bundle_revision_sha256) = 64),
    CHECK (fetched_at IS NULL OR fetched_at >= 0)
) STRICT;
