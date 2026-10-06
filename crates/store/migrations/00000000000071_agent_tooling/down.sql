CREATE TABLE repository_configuration_downgrade_guard (
    valid INTEGER NOT NULL CHECK (valid = 1)
);

INSERT INTO repository_configuration_downgrade_guard (valid)
SELECT CASE
    WHEN configuration.payload = legacy.upgraded_payload THEN 1
    ELSE 0
END
FROM repository_configuration_legacy_keys AS legacy
LEFT JOIN durable_repository_configuration AS configuration
    ON configuration.record_key = legacy.record_key;

DROP TABLE repository_configuration_downgrade_guard;

UPDATE durable_repository_configuration
SET payload = (SELECT original_payload FROM repository_configuration_legacy_keys
    WHERE record_key = durable_repository_configuration.record_key)
WHERE record_key IN (SELECT record_key FROM repository_configuration_legacy_keys);

DROP TABLE repository_configuration_legacy_keys;
DROP TABLE mcp_server_activations;
DROP TABLE agent_tool_calls;
DROP TABLE agent_run_provenance;
