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

CREATE TABLE stack_operation (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(id) > 0),
    stack_id TEXT NOT NULL CHECK (length(stack_id) > 0),
    repository_identity TEXT NOT NULL CHECK (length(repository_identity) > 0),
    kind TEXT NOT NULL CHECK (kind IN ('restack', 'submit', 'import')),
    state TEXT NOT NULL CHECK (
        state IN ('planned', 'running', 'paused', 'completed', 'aborted', 'failed')
    ),
    paused_json TEXT CHECK ((state = 'paused') = (paused_json IS NOT NULL)),
    failure_detail TEXT CHECK ((state = 'failed') = (failure_detail IS NOT NULL)),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
, merge_base_collapse_json TEXT) STRICT;

CREATE TABLE stack_operation_restore_edge (
    operation_id TEXT NOT NULL REFERENCES stack_operation(id) ON DELETE CASCADE,
    child_branch TEXT NOT NULL CHECK (length(child_branch) > 0),
    parent_branch TEXT NOT NULL CHECK (length(parent_branch) > 0),
    fork_oid TEXT NOT NULL CHECK (length(fork_oid) > 0),
    is_primary INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
    PRIMARY KEY (operation_id, child_branch, parent_branch),
    CHECK (child_branch <> parent_branch)
) STRICT;

CREATE TABLE "stack_operation_step" (
    operation_id TEXT NOT NULL REFERENCES stack_operation(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    branch_name TEXT NOT NULL CHECK (length(branch_name) > 0),
    action_json TEXT NOT NULL CHECK (length(action_json) > 0),
    state TEXT NOT NULL CHECK (
        state IN ('pending', 'applied', 'not_applied', 'diverged', 'failed', 'rolled_back', 'skipped', 'dispatching', 'uncertain')
    ),
    resolution TEXT CHECK (
        resolution IS NULL OR resolution IN ('cherry_pick', 'synthetic_anchor', 'structural')
    ),
    action_version INTEGER NOT NULL DEFAULT 1 CHECK (action_version IN (1, 2, 3)),
    resolution_engine_version INTEGER CHECK (
        resolution_engine_version IS NULL
        OR resolution_engine_version BETWEEN 0 AND 4294967295
    ),
    resolution_provenance TEXT CHECK (
        resolution_provenance IS NULL
        OR resolution_provenance IN ('automatic', 'human_approved')
    ),
    CHECK (
        (resolution IS 'structural') = (resolution_engine_version IS NOT NULL)
        AND (resolution IS 'structural') = (resolution_provenance IS NOT NULL)
    ),
    PRIMARY KEY (operation_id, ordinal)
) STRICT;

CREATE TABLE stack_revision (
    repository_identity TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

CREATE TABLE stack (
    id TEXT PRIMARY KEY NOT NULL CHECK (length(id) > 0),
    repository_identity TEXT NOT NULL CHECK (length(repository_identity) > 0),
    trunk_branch TEXT NOT NULL CHECK (length(trunk_branch) > 0),
    schema_version INTEGER NOT NULL CHECK (schema_version > 0),
    provenance TEXT NOT NULL CHECK (provenance IN ('native', 'discovered', 'imported')),
    discovered_provider TEXT CHECK (
        (provenance = 'discovered') = (discovered_provider IS NOT NULL)
    ),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
, display_name TEXT) STRICT;

CREATE TABLE stack_node (
    stack_id TEXT NOT NULL REFERENCES stack(id) ON DELETE CASCADE,
    branch_name TEXT NOT NULL CHECK (length(branch_name) > 0),
    tip_oid TEXT NOT NULL,
    PRIMARY KEY (stack_id, branch_name)
) STRICT;

CREATE TABLE stack_provider_binding (
    stack_id TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    provider TEXT NOT NULL CHECK (provider IN ('github', 'gitlab')),
    account_id TEXT NOT NULL CHECK (length(account_id) > 0),
    remote_repository_id TEXT NOT NULL CHECK (length(remote_repository_id) > 0),
    change_request_number INTEGER NOT NULL CHECK (change_request_number > 0),
    last_seen_head_oid TEXT NOT NULL,
    target_branch TEXT NOT NULL CHECK (length(target_branch) > 0),
    state TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged', 'locked')), source_repository_id TEXT
    CHECK (source_repository_id IS NULL OR length(source_repository_id) > 0),
    PRIMARY KEY (stack_id, branch_name),
    FOREIGN KEY (stack_id, branch_name)
        REFERENCES stack_node(stack_id, branch_name) ON DELETE CASCADE
) STRICT;

CREATE TABLE stack_native_chain_override (
    stack_id TEXT NOT NULL,
    fork_branch TEXT NOT NULL,
    native_child_branch TEXT NOT NULL CHECK (length(native_child_branch) > 0),
    PRIMARY KEY (stack_id, fork_branch),
    FOREIGN KEY (stack_id, fork_branch)
        REFERENCES stack_node(stack_id, branch_name) ON DELETE CASCADE,
    FOREIGN KEY (stack_id, native_child_branch)
        REFERENCES stack_node(stack_id, branch_name) ON DELETE CASCADE,
    CHECK (fork_branch <> native_child_branch)
) STRICT;

CREATE TABLE stack_frozen_branch (
    stack_id TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    PRIMARY KEY (stack_id, branch_name),
    FOREIGN KEY (stack_id, branch_name)
        REFERENCES stack_node(stack_id, branch_name) ON DELETE CASCADE
) STRICT;

CREATE TABLE stack_edge (
    stack_id TEXT NOT NULL,
    child_branch TEXT NOT NULL,
    parent_branch TEXT NOT NULL CHECK (length(parent_branch) > 0),
    fork_oid TEXT NOT NULL,
    is_primary INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
    PRIMARY KEY (stack_id, child_branch, parent_branch),
    FOREIGN KEY (stack_id, child_branch)
        REFERENCES stack_node(stack_id, branch_name) ON DELETE CASCADE,
    CHECK (child_branch <> parent_branch)
) STRICT;

CREATE TABLE stack_import (
    stack_id TEXT PRIMARY KEY NOT NULL REFERENCES stack(id) ON DELETE CASCADE,
    tool TEXT NOT NULL CHECK (tool IN ('gh_stack', 'graphite', 'git_butler')),
    location TEXT NOT NULL CHECK (length(location) > 0),
    detected_format TEXT NOT NULL CHECK (length(detected_format) > 0),
    detected_version TEXT NOT NULL CHECK (length(detected_version) > 0),
    imported_snapshot_digest TEXT NOT NULL CHECK (length(imported_snapshot_digest) > 0),
    imported_at INTEGER NOT NULL CHECK (imported_at >= 0)
) STRICT;

CREATE INDEX dropped_entity_change_scope ON dropped_entity_change (repository_identity, stack_id, state, recorded_at_unix_ms, id);

CREATE INDEX dropped_entity_change_operation ON dropped_entity_change (repository_identity, operation_id, branch_name);

CREATE INDEX stack_operation_repository_identity ON stack_operation(repository_identity);

CREATE INDEX stack_operation_stack_id ON stack_operation(stack_id);

CREATE INDEX stack_repository_identity ON stack(repository_identity);

CREATE TRIGGER stack_revision_insert AFTER INSERT ON stack
BEGIN
    INSERT INTO stack_revision (repository_identity, revision)
    VALUES (NEW.repository_identity, 1)
    ON CONFLICT(repository_identity) DO UPDATE SET revision = revision + 1;
END;

CREATE TRIGGER stack_revision_update AFTER UPDATE ON stack
BEGIN
    INSERT INTO stack_revision (repository_identity, revision)
    VALUES (NEW.repository_identity, 1)
    ON CONFLICT(repository_identity) DO UPDATE SET revision = revision + 1;
END;

CREATE TRIGGER stack_revision_delete AFTER DELETE ON stack
BEGIN
    INSERT INTO stack_revision (repository_identity, revision)
    VALUES (OLD.repository_identity, 1)
    ON CONFLICT(repository_identity) DO UPDATE SET revision = revision + 1;
END;

CREATE UNIQUE INDEX stack_edge_primary_unique
    ON stack_edge(stack_id, child_branch) WHERE is_primary = 1;
