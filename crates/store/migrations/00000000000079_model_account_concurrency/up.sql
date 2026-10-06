UPDATE durable_account_registry
SET payload = CAST(
    x'01' || json_set(
        CAST(substr(payload, 2) AS TEXT),
        '$.schemaVersion',
        2,
        '$.accounts',
        json((
            SELECT json_group_array(json_set(value, '$.concurrencyCap', 1))
            FROM json_each(CAST(substr(payload, 2) AS TEXT), '$.accounts')
        ))
    ) AS BLOB
)
WHERE substr(payload, 1, 1) = x'01'
    AND json_extract(CAST(substr(payload, 2) AS TEXT), '$.schemaVersion') = 1;
