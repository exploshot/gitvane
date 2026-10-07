ALTER TABLE pool_history_retention_settings ADD COLUMN sweep_generation INTEGER NOT NULL DEFAULT 0 CHECK (sweep_generation >= 0);
ALTER TABLE pool_history_retention_settings ADD COLUMN sweep_status TEXT NOT NULL DEFAULT 'completed' CHECK (sweep_status IN ('pending', 'completed', 'failed'));
ALTER TABLE pool_history_retention_settings ADD COLUMN sweep_failure_reason TEXT;
