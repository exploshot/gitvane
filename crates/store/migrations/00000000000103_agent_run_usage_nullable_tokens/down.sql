ALTER TABLE agent_run_usage RENAME TO agent_run_usage_nullable;

CREATE TABLE agent_run_usage (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    input_tokens INTEGER NOT NULL CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL CHECK (output_tokens >= 0),
    cached_input_tokens INTEGER NOT NULL CHECK (cached_input_tokens >= 0),
    cache_creation_input_tokens INTEGER NOT NULL CHECK (cache_creation_input_tokens >= 0),
    cost_micros_usd INTEGER CHECK (cost_micros_usd >= 0)
) STRICT;

INSERT INTO agent_run_usage (run_id, input_tokens, output_tokens, cached_input_tokens, cache_creation_input_tokens, cost_micros_usd)
SELECT run_id, COALESCE(input_tokens, 0), COALESCE(output_tokens, 0), COALESCE(cached_input_tokens, 0), COALESCE(cache_creation_input_tokens, 0), cost_micros_usd
FROM agent_run_usage_nullable;

DROP TABLE agent_run_usage_nullable;
