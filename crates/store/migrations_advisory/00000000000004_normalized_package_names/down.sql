DROP INDEX rejected_package_normalized_lookup;
DROP INDEX rejected_package_normalized_key;
DROP INDEX affected_range_normalized_lookup;
DROP INDEX affected_package_normalized_lookup;
DROP INDEX affected_package_normalized_key;
ALTER TABLE rejected_packages DROP COLUMN normalized_name;
ALTER TABLE affected_ranges DROP COLUMN normalized_name;
ALTER TABLE affected_packages DROP COLUMN normalized_name;
