CREATE TABLE repository_command_options (
    repository_identity TEXT PRIMARY KEY NOT NULL,
    fetch_remote TEXT,
    fetch_prune INTEGER NOT NULL CHECK (fetch_prune IN (0, 1)),
    fetch_tags INTEGER NOT NULL CHECK (fetch_tags IN (0, 1)),
    pull_policy TEXT NOT NULL CHECK (pull_policy IN ('fastForwardOnly', 'merge', 'rebase')),
    push_remote TEXT
) STRICT;
