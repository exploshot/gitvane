CREATE TABLE sync_provenance (
    ecosystem TEXT PRIMARY KEY NOT NULL CHECK (ecosystem IN ('npm', 'cratesIo')),
    revision TEXT NOT NULL CHECK (length(revision) = 64),
    fetched_at INTEGER NOT NULL CHECK (fetched_at >= 0)
) STRICT;
CREATE TABLE advisories (
    ecosystem TEXT NOT NULL REFERENCES sync_provenance(ecosystem) ON DELETE CASCADE,
    identifier TEXT NOT NULL,
    summary TEXT NOT NULL,
    severity_json TEXT NOT NULL,
    links_json TEXT NOT NULL,
    source_licence TEXT NOT NULL,
    withdrawn INTEGER NOT NULL CHECK (withdrawn IN (0, 1)),
    PRIMARY KEY (ecosystem, identifier)
) STRICT;
CREATE TABLE affected_packages (
    ecosystem TEXT NOT NULL,
    identifier TEXT NOT NULL,
    name TEXT NOT NULL,
    fixed_versions_json TEXT NOT NULL,
    PRIMARY KEY (ecosystem, identifier, name),
    FOREIGN KEY (ecosystem, identifier) REFERENCES advisories ON DELETE CASCADE
) STRICT;
CREATE INDEX affected_package_lookup ON affected_packages(ecosystem, name);
CREATE TABLE affected_ranges (
    ecosystem TEXT NOT NULL,
    identifier TEXT NOT NULL,
    name TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    introduced TEXT NOT NULL,
    fixed TEXT,
    PRIMARY KEY (ecosystem, identifier, name, ordinal),
    FOREIGN KEY (ecosystem, identifier, name) REFERENCES affected_packages ON DELETE CASCADE
) STRICT;
CREATE TABLE aliases (
    ecosystem TEXT NOT NULL,
    identifier TEXT NOT NULL,
    alias TEXT NOT NULL,
    PRIMARY KEY (ecosystem, identifier, alias),
    FOREIGN KEY (ecosystem, identifier) REFERENCES advisories ON DELETE CASCADE
) STRICT;
