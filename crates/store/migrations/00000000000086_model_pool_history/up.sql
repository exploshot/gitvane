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
SELECT lease.key, json_extract(lease.value, '$.generation'),
       json_extract(lease.value, '$.account_id')
FROM model_account_pool_state AS pool,
     json_each(CASE WHEN json_valid(pool.state_json) THEN pool.state_json ELSE '{}' END, '$.leases') AS lease
WHERE json_type(lease.value, '$.generation') = 'integer'
  AND json_extract(lease.value, '$.generation') > 0
  AND json_type(lease.value, '$.account_id') = 'text';

CREATE TABLE model_pool_capacity_samples (
    id INTEGER PRIMARY KEY,
    observed_at_ms INTEGER NOT NULL CHECK (observed_at_ms > 0),
    eligible_slots INTEGER NOT NULL CHECK (eligible_slots >= 0),
    cooling_slots INTEGER NOT NULL CHECK (cooling_slots >= 0)
) STRICT;
