CREATE TABLE repository_provider_link (
    id TEXT PRIMARY KEY NOT NULL,
    local_repository_id TEXT NOT NULL UNIQUE REFERENCES repository(id) ON DELETE RESTRICT,
    provider_repository_id TEXT NOT NULL UNIQUE
        REFERENCES provider_repository(id) ON DELETE RESTRICT,
    updated_at INTEGER NOT NULL
) STRICT;
