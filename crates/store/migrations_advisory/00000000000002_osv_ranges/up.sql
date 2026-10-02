ALTER TABLE affected_packages ADD COLUMN affected_versions_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE affected_ranges ADD COLUMN kind TEXT NOT NULL DEFAULT '"semver"' CHECK (kind IN ('"semver"', '"ecosystem"'));
ALTER TABLE affected_ranges ADD COLUMN last_affected TEXT;
ALTER TABLE affected_ranges ADD COLUMN range_limit TEXT;
