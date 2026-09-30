DELETE FROM review_analysis;

CREATE TABLE review_analysis_sections (
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE,
    section_node_id TEXT NOT NULL,
    file_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (review_analysis_id, section_node_id)
) STRICT;
