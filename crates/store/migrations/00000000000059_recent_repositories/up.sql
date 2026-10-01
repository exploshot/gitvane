CREATE TABLE recent_repository_import (
    profile TEXT PRIMARY KEY NOT NULL
) STRICT;

CREATE TABLE recent_repository (
    profile TEXT NOT NULL,
    path TEXT NOT NULL,
    opened_at INTEGER NOT NULL CHECK (opened_at >= 0),
    PRIMARY KEY (profile, path)
) STRICT;
