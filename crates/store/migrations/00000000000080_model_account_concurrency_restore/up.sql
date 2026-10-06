CREATE TABLE IF NOT EXISTS model_account_concurrency_restore (
    account_id TEXT PRIMARY KEY,
    concurrency_cap INTEGER NOT NULL CHECK (concurrency_cap > 0)
) STRICT;
UPDATE durable_account_registry
SET payload = CAST(
    x'01' || json_set(
        CAST(substr(payload, 2) AS TEXT),
        '$.accounts',
        json((
            SELECT json_group_array(json_set(
                value,
                '$.concurrencyCap',
                COALESCE(
                    (SELECT concurrency_cap FROM model_account_concurrency_restore
                     WHERE account_id = json_extract(value, '$.id')),
                    json_extract(value, '$.concurrencyCap')
                )
            ))
            FROM json_each(CAST(substr(payload, 2) AS TEXT), '$.accounts')
        ))
    ) AS BLOB
)
WHERE substr(payload, 1, 1) = x'01'
  AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 2
  AND EXISTS (SELECT 1 FROM model_account_concurrency_restore);
DROP TABLE model_account_concurrency_restore;
