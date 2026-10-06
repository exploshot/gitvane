CREATE TABLE agent_run_inbox_wakes (
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    delivery_id TEXT NOT NULL REFERENCES bus_deliveries(id) ON DELETE CASCADE,
    wake_revision INTEGER NOT NULL CHECK (wake_revision >= 0),
    PRIMARY KEY (run_id, delivery_id)
);
