UPDATE durable_app_settings
SET payload = CAST(x'01' || CAST(json_set(CAST(substr(payload, 2) AS TEXT), '$.diffLayout', 'unified') AS BLOB) AS BLOB)
WHERE record_key = 'current'
  AND substr(payload, 1, 1) = x'01'
  AND CASE WHEN json_valid(CAST(substr(payload, 2) AS TEXT))
    THEN json_type(CAST(substr(payload, 2) AS TEXT), '$.diffLayout') IS NULL
    ELSE 0 END;
