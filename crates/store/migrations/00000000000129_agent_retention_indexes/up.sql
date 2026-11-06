CREATE INDEX model_pool_bindings_released_order
    ON model_pool_bindings(released_at_ms, run_id, generation);
CREATE INDEX model_pool_bindings_unreleased
    ON model_pool_bindings(run_id, generation)
    WHERE released_at_ms IS NULL;
CREATE INDEX agent_runs_retention_order
    ON agent_runs(updated_at_ms, run_id);
