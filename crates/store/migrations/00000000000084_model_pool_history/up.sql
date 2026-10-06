CREATE TABLE model_pool_bindings (
    run_id TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    account_id TEXT NOT NULL,
    model TEXT,
    lane TEXT,
    vendor TEXT,
    version TEXT,
    taken_at_ms INTEGER CHECK (taken_at_ms > 0),
    released_at_ms INTEGER CHECK (released_at_ms >= taken_at_ms),
    limit_kind TEXT,
    limit_source TEXT,
    reset_kind TEXT,
    reset_at_ms INTEGER,
    PRIMARY KEY (run_id, generation)
) STRICT;

CREATE INDEX model_pool_bindings_account_window ON model_pool_bindings(account_id, taken_at_ms);

INSERT INTO model_pool_bindings (run_id, generation, account_id)
SELECT CASE WHEN length(lease.key) = 32
                 AND lease.key NOT GLOB '*[^0-9a-f]*'
            THEN lease.key END,
       CASE WHEN json_type(lease.value, '$.generation') = 'integer'
            THEN json_extract(lease.value, '$.generation') END,
       CASE WHEN json_type(lease.value, '$.account_id') = 'text'
                 AND length(json_extract(lease.value, '$.account_id')) = 36
                 AND substr(json_extract(lease.value, '$.account_id'), 9, 1) = '-'
                 AND substr(json_extract(lease.value, '$.account_id'), 14, 1) = '-'
                 AND substr(json_extract(lease.value, '$.account_id'), 19, 1) = '-'
                 AND substr(json_extract(lease.value, '$.account_id'), 24, 1) = '-'
                 AND length(replace(json_extract(lease.value, '$.account_id'), '-', '')) = 32
                 AND replace(json_extract(lease.value, '$.account_id'), '-', '') NOT GLOB '*[^0-9a-f]*'
            THEN json_extract(lease.value, '$.account_id') END
FROM model_account_pool_state AS pool,
     json_each(pool.state_json, '$.leases') AS lease
UNION ALL
SELECT '', 0, NULL
FROM model_account_pool_state AS pool
WHERE json_valid(pool.state_json) = 0
   OR json_type(pool.state_json, '$.leases') IS NOT 'object';

CREATE TABLE model_pool_capacity_samples (
    id INTEGER PRIMARY KEY,
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms > 0),
    eligible_slots INTEGER NOT NULL CHECK (eligible_slots >= 0),
    cooling_slots INTEGER NOT NULL CHECK (cooling_slots >= 0)
) STRICT;
