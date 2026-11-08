CREATE TABLE durable_import_completion (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    migration_id TEXT NOT NULL CHECK (migration_id IN ('redb-durable-v12', 'fresh-durable-v12')),
    source_path TEXT NOT NULL,
    source_version INTEGER NOT NULL CHECK (source_version IN (0, 11)),
    imported_counts TEXT NOT NULL
);
