CREATE TABLE model_account_pool_state (
    record_key INTEGER PRIMARY KEY CHECK (record_key = 1),
    state_json TEXT NOT NULL
) STRICT;
