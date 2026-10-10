ALTER TABLE repository_settings ADD COLUMN os_sandbox_agents_enabled INTEGER NOT NULL DEFAULT 0 CHECK (os_sandbox_agents_enabled IN (0, 1));
