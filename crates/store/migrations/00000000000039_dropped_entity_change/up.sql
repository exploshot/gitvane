CREATE TABLE dropped_entity_change (
    id INTEGER PRIMARY KEY NOT NULL,
    repository_identity TEXT NOT NULL CHECK (length(repository_identity) > 0),
    stack_id TEXT NOT NULL CHECK (length(stack_id) > 0),
    operation_id TEXT NOT NULL CHECK (length(operation_id) > 0),
    branch_name TEXT NOT NULL CHECK (length(branch_name) > 0),
    entity_kind TEXT NOT NULL CHECK (length(entity_kind) > 0),
    qualified_name TEXT NOT NULL CHECK (length(qualified_name) > 0),
    file_path TEXT NOT NULL CHECK (length(file_path) > 0),
    trunk_commit_oid TEXT NOT NULL CHECK (length(trunk_commit_oid) = 40),
    resolved_commit_oid TEXT NOT NULL CHECK (length(resolved_commit_oid) = 40),
    content_sha256 TEXT NOT NULL CHECK (length(content_sha256) = 64),
    dropped_text TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'committed')),
    recorded_at_unix_ms INTEGER NOT NULL,
    reviewed_at_unix_ms INTEGER,
    UNIQUE (repository_identity, stack_id, operation_id, branch_name, entity_kind, qualified_name, file_path, trunk_commit_oid, resolved_commit_oid, content_sha256)
) STRICT;
CREATE INDEX dropped_entity_change_scope ON dropped_entity_change (repository_identity, stack_id, state, recorded_at_unix_ms, id);
CREATE INDEX dropped_entity_change_operation ON dropped_entity_change (repository_identity, operation_id, branch_name);
