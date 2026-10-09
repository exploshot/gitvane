ALTER TABLE provider_repository ADD COLUMN superseded INTEGER NOT NULL DEFAULT 0 CHECK (superseded IN (0, 1));

DROP INDEX provider_repository_account_full_path;

CREATE INDEX provider_repository_account_full_path
    ON provider_repository(provider_account_id, full_path COLLATE NOCASE)
    WHERE superseded = 0;
