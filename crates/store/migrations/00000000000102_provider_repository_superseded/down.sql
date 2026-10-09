DROP INDEX provider_repository_account_full_path;

CREATE INDEX provider_repository_account_full_path
    ON provider_repository(provider_account_id, full_path COLLATE NOCASE);

ALTER TABLE provider_repository DROP COLUMN superseded;
