CREATE TABLE repository_settings (
    repository_identity TEXT PRIMARY KEY NOT NULL,
    structural_merge_enabled INTEGER NOT NULL CHECK (structural_merge_enabled IN (0, 1))
) STRICT;
