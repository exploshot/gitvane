CREATE TABLE repository_configuration_upgrade_guard (
    valid INTEGER NOT NULL CHECK (valid = 1)
);

INSERT INTO repository_configuration_upgrade_guard (valid)
SELECT CASE
    WHEN hex(substr(payload, 1, 1)) NOT IN ('01', '02') THEN 0
    WHEN json_valid(CAST(substr(payload, 2) AS TEXT)) = 0 THEN 0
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
