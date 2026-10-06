ALTER TABLE affected_packages ADD COLUMN normalized_name TEXT NOT NULL DEFAULT '';
ALTER TABLE affected_ranges ADD COLUMN normalized_name TEXT NOT NULL DEFAULT '';
ALTER TABLE rejected_packages ADD COLUMN normalized_name TEXT NOT NULL DEFAULT '';
UPDATE affected_packages SET normalized_name = CASE ecosystem WHEN 'cratesIo' THEN lower(replace(name, '_', '-')) ELSE lower(name) END;
UPDATE affected_ranges SET normalized_name = CASE ecosystem WHEN 'cratesIo' THEN lower(replace(name, '_', '-')) ELSE lower(name) END;
UPDATE rejected_packages SET normalized_name = CASE ecosystem WHEN 'cratesIo' THEN lower(replace(name, '_', '-')) ELSE lower(name) END;
CREATE TEMP TABLE migration_four_packages AS
SELECT p.ecosystem, p.identifier, p.normalized_name, min(p.name) AS name,
    (SELECT json_group_array(value) FROM
        (SELECT DISTINCT value FROM affected_packages AS v, json_each(v.fixed_versions_json)
         WHERE v.ecosystem = p.ecosystem AND v.identifier = p.identifier AND v.normalized_name = p.normalized_name
         ORDER BY value)) AS fixed_versions_json,
    (SELECT json_group_array(value) FROM
        (SELECT DISTINCT value FROM affected_packages AS v, json_each(v.affected_versions_json)
         WHERE v.ecosystem = p.ecosystem AND v.identifier = p.identifier AND v.normalized_name = p.normalized_name
         ORDER BY value)) AS affected_versions_json
FROM affected_packages AS p
GROUP BY p.ecosystem, p.identifier, p.normalized_name;
CREATE TEMP TABLE migration_four_ranges AS
SELECT r.ecosystem, r.identifier, p.name, p.normalized_name,
    row_number() OVER (PARTITION BY r.ecosystem, r.identifier, r.normalized_name ORDER BY r.introduced, r.fixed, r.kind, r.last_affected, r.range_limit) - 1 AS ordinal,
    r.introduced, r.fixed, r.kind, r.last_affected, r.range_limit
FROM (SELECT DISTINCT ecosystem, identifier, normalized_name, introduced, fixed, kind, last_affected, range_limit FROM affected_ranges) AS r
JOIN migration_four_packages AS p ON p.ecosystem = r.ecosystem AND p.identifier = r.identifier AND p.normalized_name = r.normalized_name;
CREATE TEMP TABLE migration_four_limits AS SELECT 256 AS package_ranges, 4096 AS affected_versions;
CREATE TEMP TABLE migration_four_invalid_ecosystems AS
SELECT DISTINCT ecosystem FROM (
    SELECT ecosystem FROM migration_four_ranges
    GROUP BY ecosystem, identifier, normalized_name HAVING count(*) > (SELECT package_ranges FROM migration_four_limits)
    UNION ALL
    SELECT ecosystem FROM migration_four_packages
    WHERE json_array_length(fixed_versions_json) > (SELECT package_ranges FROM migration_four_limits)
       OR json_array_length(affected_versions_json) > (SELECT affected_versions FROM migration_four_limits)
    UNION ALL
    SELECT ecosystem FROM migration_four_packages
    GROUP BY ecosystem, normalized_name HAVING count(*) > (SELECT package_ranges FROM migration_four_limits)
    UNION ALL
    SELECT ecosystem FROM rejected_packages
    GROUP BY ecosystem, normalized_name HAVING count(DISTINCT identifier) > (SELECT package_ranges FROM migration_four_limits)
);
DELETE FROM affected_ranges WHERE ecosystem IN (SELECT ecosystem FROM migration_four_invalid_ecosystems);
DELETE FROM affected_packages WHERE ecosystem IN (SELECT ecosystem FROM migration_four_invalid_ecosystems);
DELETE FROM aliases WHERE ecosystem IN (SELECT ecosystem FROM migration_four_invalid_ecosystems);
DELETE FROM rejected_packages WHERE ecosystem IN (SELECT ecosystem FROM migration_four_invalid_ecosystems);
DELETE FROM advisories WHERE ecosystem IN (SELECT ecosystem FROM migration_four_invalid_ecosystems);
DELETE FROM sync_provenance WHERE ecosystem IN (SELECT ecosystem FROM migration_four_invalid_ecosystems);
DELETE FROM affected_ranges;
DELETE FROM affected_packages;
INSERT INTO affected_packages (ecosystem, identifier, name, normalized_name, fixed_versions_json, affected_versions_json)
SELECT ecosystem, identifier, name, normalized_name, fixed_versions_json, affected_versions_json FROM migration_four_packages
WHERE ecosystem IN (SELECT ecosystem FROM sync_provenance);
INSERT INTO affected_ranges (ecosystem, identifier, name, normalized_name, ordinal, introduced, fixed, kind, last_affected, range_limit)
SELECT ecosystem, identifier, name, normalized_name, ordinal, introduced, fixed, kind, last_affected, range_limit FROM migration_four_ranges
WHERE ecosystem IN (SELECT ecosystem FROM sync_provenance);
DROP TABLE migration_four_invalid_ecosystems;
DROP TABLE migration_four_limits;
DROP TABLE migration_four_ranges;
DROP TABLE migration_four_packages;
DELETE FROM rejected_packages WHERE rowid NOT IN
    (SELECT min(rowid) FROM rejected_packages GROUP BY ecosystem, normalized_name, identifier);
CREATE UNIQUE INDEX affected_package_normalized_key ON affected_packages(ecosystem, identifier, normalized_name);
CREATE INDEX affected_package_normalized_lookup ON affected_packages(ecosystem, normalized_name);
CREATE INDEX affected_range_normalized_lookup ON affected_ranges(ecosystem, normalized_name);
CREATE UNIQUE INDEX rejected_package_normalized_key ON rejected_packages(ecosystem, normalized_name, identifier);
CREATE INDEX rejected_package_normalized_lookup ON rejected_packages(ecosystem, normalized_name);
