CREATE TEMP TABLE jira_tracker_downgrade_guard (value INTEGER NOT NULL CHECK (value = 0));
INSERT INTO jira_tracker_downgrade_guard (value)
SELECT 1 FROM durable_tracker_connections
WHERE substr(payload, 1, 1) = x'01'
  AND CASE WHEN json_valid(CAST(substr(payload, 2) AS TEXT))
    THEN json_extract(CAST(substr(payload, 2) AS TEXT), '$.source') = 'jira'
    ELSE 0 END;
DROP TABLE jira_tracker_downgrade_guard;
UPDATE durable_tracker_connections
SET payload = CAST(x'01' || CAST(json_remove(CAST(substr(payload, 2) AS TEXT), '$.source') AS BLOB) AS BLOB)
WHERE substr(payload, 1, 1) = x'01'
  AND CASE WHEN json_valid(CAST(substr(payload, 2) AS TEXT))
    THEN json_extract(CAST(substr(payload, 2) AS TEXT), '$.source') = 'youTrack'
    ELSE 0 END;
