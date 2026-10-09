CREATE TABLE flow_executions (
    id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL REFERENCES flow_definitions(id),
    created_at_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    execution_json TEXT NOT NULL
);

CREATE INDEX flow_executions_flow_id ON flow_executions(flow_id, created_at_ms DESC, id DESC);

CREATE TABLE flow_execution_agent_runs (
    run_id TEXT PRIMARY KEY NOT NULL,
    execution_id TEXT NOT NULL REFERENCES flow_executions(id)
);

CREATE INDEX flow_execution_agent_runs_execution_id ON flow_execution_agent_runs(execution_id);
