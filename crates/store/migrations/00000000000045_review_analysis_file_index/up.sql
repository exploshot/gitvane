CREATE TABLE review_analysis_file_index (
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE,
    file_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (review_analysis_id, file_id)
) STRICT;

CREATE INDEX review_analysis_file_index_ordinal ON review_analysis_file_index (
    review_analysis_id, ordinal
);

ALTER TABLE review_analysis ADD COLUMN generation TEXT NOT NULL DEFAULT '';
ALTER TABLE review_analysis ADD COLUMN order_rule_digest TEXT NOT NULL DEFAULT '';
