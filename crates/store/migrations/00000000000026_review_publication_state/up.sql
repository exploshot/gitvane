CREATE TABLE pull_request_review_publication_state (
    pull_request_id TEXT PRIMARY KEY NOT NULL,
    lifetime_epoch INTEGER NOT NULL CHECK (lifetime_epoch >= 1),
    publication_generation INTEGER NOT NULL CHECK (publication_generation >= 0),
    projection_generation INTEGER NOT NULL CHECK (projection_generation >= 0)
) STRICT;

INSERT INTO pull_request_review_publication_state (
    pull_request_id, lifetime_epoch, publication_generation, projection_generation
)
SELECT id, 1, 0, 0 FROM pull_request;

CREATE TRIGGER pull_request_review_comparison_projection_insert
AFTER INSERT ON pull_request_review_comparison
BEGIN
    UPDATE pull_request_review_publication_state
    SET projection_generation = projection_generation + 1
    WHERE pull_request_id = NEW.pull_request_id;
END;

CREATE TRIGGER pull_request_review_comparison_projection_update
AFTER UPDATE ON pull_request_review_comparison
BEGIN
    UPDATE pull_request_review_publication_state
    SET projection_generation = projection_generation + 1
    WHERE pull_request_id = OLD.pull_request_id;
    UPDATE pull_request_review_publication_state
    SET projection_generation = projection_generation + 1
    WHERE pull_request_id = NEW.pull_request_id
        AND NEW.pull_request_id != OLD.pull_request_id;
END;

CREATE TRIGGER pull_request_review_comparison_projection_delete
AFTER DELETE ON pull_request_review_comparison
BEGIN
    UPDATE pull_request_review_publication_state
    SET projection_generation = projection_generation + 1
    WHERE pull_request_id = OLD.pull_request_id;
END;

CREATE TABLE review_analysis_v26 (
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
    CHECK (length(reconciliation_digest) = 64),
    CHECK (length(payload) = payload_bytes),
    CHECK ((is_valid = 1 AND invalidated_at IS NULL) OR (is_valid = 0 AND invalidated_at IS NOT NULL))
) STRICT;

INSERT INTO review_analysis_v26 SELECT * FROM review_analysis;

CREATE TABLE review_analysis_node_expansion_v26 (
    id INTEGER PRIMARY KEY NOT NULL,
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis_v26(id) ON DELETE CASCADE,
    node_kind TEXT NOT NULL CHECK (node_kind IN ('file', 'section')),
    file_id TEXT NOT NULL,
    section_id TEXT,
    CHECK (
        (node_kind = 'file' AND section_id IS NULL)
        OR (node_kind = 'section' AND section_id IS NOT NULL)
    )
) STRICT;

INSERT INTO review_analysis_node_expansion_v26 SELECT * FROM review_analysis_node_expansion;
DROP TABLE review_analysis_node_expansion;
DROP TABLE review_analysis;
ALTER TABLE review_analysis_v26 RENAME TO review_analysis;
ALTER TABLE review_analysis_node_expansion_v26 RENAME TO review_analysis_node_expansion;

CREATE UNIQUE INDEX review_analysis_current_scope ON review_analysis (
    provider_account_id, provider_repository_id, pull_request_id, effective_base_oid, head_oid
) WHERE is_valid = 1;

CREATE INDEX review_analysis_current_lookup ON review_analysis (
    provider_account_id, provider_repository_id, pull_request_id, effective_base_oid, head_oid, is_valid
);

CREATE INDEX review_analysis_invalid_head_pruning ON review_analysis (
    pull_request_id, is_valid, invalidated_at
);

CREATE UNIQUE INDEX review_analysis_node_expansion_shape ON review_analysis_node_expansion (
    review_analysis_id, node_kind, file_id, COALESCE(section_id, '')
);
