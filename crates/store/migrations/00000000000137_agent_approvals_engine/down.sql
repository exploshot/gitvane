CREATE TABLE mcp_approval_scope (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    scope TEXT NOT NULL CHECK (scope IN ('per_run', 'per_repository', 'global'))
) STRICT;

INSERT INTO mcp_approval_scope (singleton, scope) VALUES (1, 'global');

CREATE TABLE mcp_approval_policy_digests (
    repository_identity TEXT PRIMARY KEY NOT NULL CHECK (repository_identity <> ''),
    active_digest TEXT NOT NULL CHECK (
        length(active_digest) = 64 AND active_digest NOT GLOB '*[^0-9a-f]*'
    )
) STRICT;

CREATE TABLE mcp_approval_boundaries (
    repository_identity TEXT PRIMARY KEY NOT NULL CHECK (repository_identity <> ''),
    last_invalidated_approval_id INTEGER NOT NULL CHECK (last_invalidated_approval_id >= 0)
) STRICT;

CREATE TABLE mcp_tool_approvals (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    scope TEXT NOT NULL CHECK (scope IN ('per_run', 'per_repository', 'global')),
    run_id TEXT NOT NULL,
    repository_identity TEXT NOT NULL,
    origin_repository_identity TEXT NOT NULL CHECK (origin_repository_identity <> ''),
    configuration_digest TEXT NOT NULL,
    tool TEXT NOT NULL CHECK (tool IN (
        'repository_status', 'commit_diff', 'review_suggestion_draft',
        'commit_proposal', 'conflict_proposal'
    )),
    CHECK (
        (scope = 'global' AND run_id = '' AND repository_identity = '') OR
        (scope = 'per_repository' AND run_id = '' AND repository_identity <> '') OR
        (scope = 'per_run' AND run_id <> '' AND repository_identity <> '')
    ),
    UNIQUE (scope, run_id, repository_identity, origin_repository_identity, configuration_digest, tool)
) STRICT;

CREATE TABLE mcp_server_activations (
    repository_identity TEXT NOT NULL,
    server_id TEXT NOT NULL,
    definition_digest TEXT NOT NULL,
    active INTEGER NOT NULL CHECK (active IN (0, 1)),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms > 0),
    PRIMARY KEY (repository_identity, server_id)
) STRICT;

CREATE TABLE agent_egress_host_approvals (
    repository_identity TEXT NOT NULL,
    host_set_digest TEXT NOT NULL,
    PRIMARY KEY (repository_identity, host_set_digest)
);
