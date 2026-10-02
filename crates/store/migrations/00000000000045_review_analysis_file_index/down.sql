DROP INDEX review_analysis_file_index_ordinal;
DROP TABLE review_analysis_file_index;
ALTER TABLE review_analysis DROP COLUMN order_rule_digest;
ALTER TABLE review_analysis DROP COLUMN generation;
