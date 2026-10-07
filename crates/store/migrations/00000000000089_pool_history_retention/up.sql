CREATE TABLE pool_history_retention_settings (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    terminal_run_age_ms INTEGER NOT NULL CHECK (terminal_run_age_ms > 0),
    max_terminal_runs INTEGER NOT NULL CHECK (max_terminal_runs > 0),
    binding_age_ms INTEGER CHECK (binding_age_ms > 0),
    max_bindings INTEGER CHECK (max_bindings > 0),
    capacity_sample_limit INTEGER NOT NULL CHECK (capacity_sample_limit > 0)
) STRICT;
