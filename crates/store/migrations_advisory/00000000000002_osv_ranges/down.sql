DELETE FROM sync_provenance;
ALTER TABLE affected_ranges DROP COLUMN range_limit;
ALTER TABLE affected_ranges DROP COLUMN last_affected;
ALTER TABLE affected_ranges DROP COLUMN kind;
ALTER TABLE affected_packages DROP COLUMN affected_versions_json;
