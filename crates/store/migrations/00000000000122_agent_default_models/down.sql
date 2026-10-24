UPDATE durable_app_settings
SET payload = CAST(x'01' || CAST(json_remove(CAST(substr(payload, 2) AS TEXT), '$.agents.codexModel', '$.agents.claudeCodeModel') AS BLOB) AS BLOB)
WHERE record_key = 'current'
  AND substr(payload, 1, 1) = x'01'
  AND CASE WHEN json_valid(CAST(substr(payload, 2) AS TEXT))
    THEN json_type(CAST(substr(payload, 2) AS TEXT), '$.agents') = 'object'
    ELSE 0 END;
