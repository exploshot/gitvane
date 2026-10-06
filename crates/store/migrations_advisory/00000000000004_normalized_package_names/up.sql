ALTER TABLE affected_packages ADD COLUMN normalized_name TEXT NOT NULL DEFAULT '';
ALTER TABLE affected_ranges ADD COLUMN normalized_name TEXT NOT NULL DEFAULT '';
ALTER TABLE rejected_packages ADD COLUMN normalized_name TEXT NOT NULL DEFAULT '';
UPDATE affected_packages SET normalized_name = CASE ecosystem WHEN 'cratesIo' THEN lower(replace(name, '_', '-')) ELSE lower(name) END;
UPDATE affected_ranges SET normalized_name = CASE ecosystem WHEN 'cratesIo' THEN lower(replace(name, '_', '-')) ELSE lower(name) END;
UPDATE rejected_packages SET normalized_name = CASE ecosystem WHEN 'cratesIo' THEN lower(replace(name, '_', '-')) ELSE lower(name) END;
CREATE INDEX affected_package_normalized_lookup ON affected_packages(ecosystem, normalized_name);
CREATE INDEX affected_range_normalized_lookup ON affected_ranges(ecosystem, normalized_name);
CREATE INDEX rejected_package_normalized_lookup ON rejected_packages(ecosystem, normalized_name);
