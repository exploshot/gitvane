DELETE FROM review_analysis;

CREATE TABLE review_analysis_chunk (
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    stack_id TEXT NOT NULL,
    payload BLOB NOT NULL,
    payload_bytes INTEGER NOT NULL CHECK (payload_bytes BETWEEN 1 AND 16777216),
    PRIMARY KEY (review_analysis_id, ordinal),
    UNIQUE (review_analysis_id, stack_id),
    CHECK (length(payload) = payload_bytes)
) STRICT;
