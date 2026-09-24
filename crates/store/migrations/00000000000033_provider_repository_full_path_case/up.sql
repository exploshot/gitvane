CREATE TEMP TABLE provider_repository_case_collisions AS
SELECT id
FROM provider_repository AS repository
WHERE EXISTS (
    SELECT 1
    FROM provider_repository AS other
    WHERE other.provider_account_id = repository.provider_account_id
      AND lower(other.full_path) = lower(repository.full_path)
      AND other.id <> repository.id
);

DROP INDEX provider_repository_account_full_path;

UPDATE provider_repository
SET full_path = lower(full_path) || '#' || id
WHERE id IN (SELECT id FROM provider_repository_case_collisions);

UPDATE provider_repository SET full_path = lower(full_path);

DROP TABLE provider_repository_case_collisions;

CREATE UNIQUE INDEX provider_repository_account_full_path
    ON provider_repository(provider_account_id, full_path);
