ALTER TABLE review_mark ADD COLUMN content_anchor TEXT CHECK (content_anchor IS NULL OR length(content_anchor) = 64);
DELETE FROM review_analysis WHERE schema_version = 'pr-review-analysis/v4';
