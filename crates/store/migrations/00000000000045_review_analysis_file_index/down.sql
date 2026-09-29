DROP TABLE review_analysis_file_index;
DELETE FROM review_analysis;
ALTER TABLE review_analysis DROP COLUMN order_rule_digest;
ALTER TABLE review_analysis DROP COLUMN generation;
