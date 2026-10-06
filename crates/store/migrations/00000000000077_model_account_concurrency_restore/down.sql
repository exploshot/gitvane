CREATE TABLE model_account_concurrency_restore (
    account_id TEXT PRIMARY KEY,
    concurrency_cap INTEGER NOT NULL CHECK (concurrency_cap > 0)
) STRICT;
INSERT INTO model_account_concurrency_restore (account_id, concurrency_cap)
SELECT json_extract(value, '$.id'), json_extract(value, '$.concurrencyCap')
FROM durable_account_registry,
     json_each(CAST(substr(payload, 2) AS TEXT), '$.accounts')
WHERE substr(payload, 1, 1) = x'01'
  AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 2;
