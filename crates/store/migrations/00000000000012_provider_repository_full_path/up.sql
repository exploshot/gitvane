ALTER TABLE provider_repository ADD COLUMN full_path TEXT NOT NULL DEFAULT '';

UPDATE provider_repository SET full_path = display_name;

-- see NGG-344: legacy display_name duplicates cannot share the new unique key.
UPDATE provider_repository
SET full_path = display_name || '#' || remote_repository_id
WHERE EXISTS (
    SELECT 1
    FROM provider_repository AS other
    WHERE other.provider_account_id = provider_repository.provider_account_id
      AND other.display_name = provider_repository.display_name
      AND other.id <> provider_repository.id
);

CREATE UNIQUE INDEX provider_repository_account_full_path
    ON provider_repository(provider_account_id, full_path);
