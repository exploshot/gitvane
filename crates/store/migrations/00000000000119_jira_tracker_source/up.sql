UPDATE durable_tracker_connections
SET payload = CAST(x'01' || CAST(json_set(CAST(substr(payload, 2) AS TEXT), '$.source', 'youTrack') AS BLOB) AS BLOB)
WHERE substr(payload, 1, 1) = x'01'
  AND CASE WHEN json_valid(CAST(substr(payload, 2) AS TEXT))
    THEN json_type(CAST(substr(payload, 2) AS TEXT), '$.source') IS NULL
    ELSE 0 END;
