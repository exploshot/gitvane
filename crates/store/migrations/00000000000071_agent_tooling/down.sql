CREATE TABLE repository_configuration_downgrade_guard (
    valid INTEGER NOT NULL CHECK (valid = 1)
);

INSERT INTO repository_configuration_downgrade_guard (valid)
SELECT CASE
    WHEN hex(substr(payload, 1, 1)) = '02'
        AND json_valid(CAST(substr(payload, 2) AS TEXT)) = 1
        AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 2
        AND json_type(CAST(substr(payload, 2) AS TEXT), '$.mcpServers') = 'array'
        AND json_array_length(CAST(substr(payload, 2) AS TEXT), '$.mcpServers') = 0 THEN 1
    ELSE 0
END
FROM durable_repository_configuration AS configuration
JOIN repository_configuration_legacy_keys AS legacy
    ON legacy.record_key = configuration.record_key
WHERE legacy.original_schema_version = 1;

DROP TABLE repository_configuration_downgrade_guard;

UPDATE durable_repository_configuration
SET payload = CAST(
    (SELECT original_encoding FROM repository_configuration_legacy_keys
        WHERE record_key = durable_repository_configuration.record_key)
    || CAST(CASE
        WHEN (SELECT original_schema_version FROM repository_configuration_legacy_keys
            WHERE record_key = durable_repository_configuration.record_key) = 1
        THEN json_remove(json_set(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion', 1),
            '$.mcpServers')
        ELSE CAST(substr(payload, 2) AS TEXT)
    END AS BLOB) AS BLOB)
WHERE record_key IN (SELECT record_key FROM repository_configuration_legacy_keys);

DROP TABLE repository_configuration_legacy_keys;
DROP TABLE mcp_server_activations;
DROP TABLE agent_tool_calls;
DROP TABLE agent_run_provenance;
