CREATE TABLE repository_configuration_upgrade_guard (
    valid INTEGER NOT NULL CHECK (valid = 1)
);

INSERT INTO repository_configuration_upgrade_guard (valid)
SELECT CASE
    WHEN hex(substr(payload, 1, 1)) NOT IN ('01', '02') THEN 0
    WHEN json_valid(CAST(substr(payload, 2) AS TEXT)) = 0 THEN 0
    WHEN json_type(CAST(substr(payload, 2) AS TEXT)) IS NOT 'object' THEN 0
    WHEN EXISTS (
        SELECT 1
        FROM json_tree(CAST(substr(payload, 2) AS TEXT)) AS child
        JOIN json_tree(CAST(substr(payload, 2) AS TEXT)) AS parent
            ON child.parent = parent.id
        LEFT JOIN json_tree(CAST(substr(payload, 2) AS TEXT)) AS grandparent
            ON parent.parent = grandparent.id
        WHERE parent.type = 'object'
            AND NOT (
                (parent.parent IS NULL AND child.key IN
                    ('schemaVersion', 'scope', 'rules', 'skills', 'mcpPolicy', 'mcpServers'))
                OR (parent.key = 'scope' AND child.key IN
                    ('kind', 'pattern', 'worktree_identity'))
                OR (parent.key = 'mcpPolicy' AND child.key IN
                    ('defaultDecision', 'entries'))
                OR (grandparent.key = 'rules' AND child.key IN
                    ('id', 'enabled', 'value'))
                OR (grandparent.key = 'skills' AND child.key IN
                    ('id', 'enabled', 'revision'))
                OR (grandparent.key = 'entries' AND child.key IN
                    ('server', 'tool', 'decision'))
                OR (grandparent.key = 'mcpServers' AND child.key IN
                    ('id', 'transport', 'executable', 'args', 'envRefs', 'workdir'))
            )
    ) THEN 0
    WHEN json_type(CAST(substr(payload, 2) AS TEXT), '$.scope') IS NOT 'object'
        OR json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.kind') IS NOT 'text'
        OR json_type(CAST(substr(payload, 2) AS TEXT), '$.rules') IS NOT 'array'
        OR json_type(CAST(substr(payload, 2) AS TEXT), '$.skills') IS NOT 'array'
        OR json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpPolicy') IS NOT 'object'
        OR json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpPolicy.entries') IS NOT 'array'
        OR json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpPolicy.defaultDecision') IS NOT 'text'
        OR json_extract(CAST(substr(payload, 2) AS TEXT), '$.mcpPolicy.defaultDecision') IS NOT 'deny'
        THEN 0
    WHEN json_extract(CAST(substr(payload, 2) AS TEXT), '$.scope.kind') NOT IN
            ('repository', 'branch_pattern', 'worktree')
        OR (json_extract(CAST(substr(payload, 2) AS TEXT), '$.scope.kind') = 'repository'
            AND (json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.pattern') IS NOT NULL
                OR json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.worktree_identity') IS NOT NULL))
        OR (json_extract(CAST(substr(payload, 2) AS TEXT), '$.scope.kind') = 'branch_pattern'
            AND (json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.pattern') IS NOT 'text'
                OR json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.worktree_identity') IS NOT NULL))
        OR (json_extract(CAST(substr(payload, 2) AS TEXT), '$.scope.kind') = 'worktree'
            AND (json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.worktree_identity') IS NOT 'text'
                OR json_type(CAST(substr(payload, 2) AS TEXT), '$.scope.pattern') IS NOT NULL))
        THEN 0
    WHEN EXISTS (
        SELECT 1
        FROM json_tree(CAST(substr(payload, 2) AS TEXT)) AS node
        LEFT JOIN json_tree(CAST(substr(payload, 2) AS TEXT)) AS parent
            ON node.parent = parent.id
        WHERE
            (parent.type = 'array' AND (
                (parent.key IN ('rules', 'skills', 'entries', 'mcpServers')
                    AND node.type IS NOT 'object')
                OR (parent.key IN ('args', 'envRefs') AND node.type IS NOT 'text')
            ))
            OR (node.type = 'object' AND (
                (parent.key = 'rules' AND (
                    json_type(node.value, '$.id') IS NOT 'text'
                    OR json_type(node.value, '$.enabled') IS NOT 'true'
                        AND json_type(node.value, '$.enabled') IS NOT 'false'
                    OR json_type(node.value, '$.value') IS NOT 'text'))
                OR (parent.key = 'skills' AND (
                    json_type(node.value, '$.id') IS NOT 'text'
                    OR json_type(node.value, '$.enabled') IS NOT 'true'
                        AND json_type(node.value, '$.enabled') IS NOT 'false'
                    OR json_type(node.value, '$.revision') IS NOT NULL
                        AND json_type(node.value, '$.revision') NOT IN ('text', 'null')))
                OR (parent.key = 'entries' AND (
                    json_type(node.value, '$.server') IS NOT 'text'
                    OR json_type(node.value, '$.tool') IS NOT 'text'
                    OR json_type(node.value, '$.decision') IS NOT 'text'
                    OR json_extract(node.value, '$.decision') NOT IN ('allow', 'deny')))
                OR (parent.key = 'mcpServers' AND (
                    json_type(node.value, '$.id') IS NOT 'text'
                    OR json_type(node.value, '$.transport') IS NOT 'text'
                    OR json_type(node.value, '$.executable') IS NOT 'text'
                    OR json_type(node.value, '$.args') IS NOT 'array'
                    OR json_type(node.value, '$.envRefs') IS NOT 'array'
                    OR json_type(node.value, '$.workdir') IS NOT NULL
                        AND json_type(node.value, '$.workdir') NOT IN ('text', 'null')))
            ))
    ) THEN 0
    WHEN hex(substr(payload, 1, 1)) = '01'
        AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 1
        AND json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpServers') IS NULL THEN 1
    WHEN hex(substr(payload, 1, 1)) = '01'
        AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 2
        AND json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpServers') = 'array' THEN 1
    WHEN hex(substr(payload, 1, 1)) = '02'
        AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 2
        AND json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpServers') = 'array' THEN 1
    ELSE 0
END
FROM durable_repository_configuration;

DROP TABLE repository_configuration_upgrade_guard;

CREATE TABLE repository_configuration_legacy_keys (
    record_key TEXT PRIMARY KEY NOT NULL,
    original_encoding BLOB NOT NULL CHECK (original_encoding = X'01'),
    original_schema_version INTEGER NOT NULL CHECK (original_schema_version IN (1, 2))
) STRICT;

INSERT INTO repository_configuration_legacy_keys
    (record_key, original_encoding, original_schema_version)
SELECT record_key, substr(payload, 1, 1),
    json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion')
FROM durable_repository_configuration
WHERE hex(substr(payload, 1, 1)) = '01';

UPDATE durable_repository_configuration
SET payload = CAST(X'02' || CAST(
    CASE WHEN json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 1
        THEN json_set(CAST(substr(payload, 2) AS TEXT),
            '$.schemaVersion', 2, '$.mcpServers', json('[]'))
        ELSE CAST(substr(payload, 2) AS TEXT)
    END AS BLOB) AS BLOB)
WHERE hex(substr(payload, 1, 1)) = '01';

CREATE TABLE agent_run_provenance (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    fence INTEGER NOT NULL CHECK (fence > 0),
    record_json TEXT NOT NULL
) STRICT;

CREATE TABLE agent_tool_calls (
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    fence INTEGER NOT NULL CHECK (fence > 0),
    record_json TEXT NOT NULL,
    PRIMARY KEY (run_id, sequence)
) STRICT;

CREATE TABLE mcp_server_activations (
    repository_identity TEXT NOT NULL,
    server_id TEXT NOT NULL,
    definition_digest TEXT NOT NULL,
    active INTEGER NOT NULL CHECK (active IN (0, 1)),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms > 0),
    PRIMARY KEY (repository_identity, server_id)
) STRICT;
