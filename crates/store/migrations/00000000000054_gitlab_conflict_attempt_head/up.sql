ALTER TABLE pull_request ADD COLUMN conflict_attempt_head_oid TEXT;
ALTER TABLE pull_request ADD COLUMN conflict_retry_after INTEGER;
ALTER TABLE pull_request ADD COLUMN conflict_target_oid TEXT;
UPDATE pull_request
SET has_conflict = NULL,
    conflict_attempt_head_oid = NULL,
    conflict_retry_after = NULL,
    facts_refreshed_at = NULL
WHERE provider_repository_id IN (
    SELECT repository.id
    FROM provider_repository AS repository
    JOIN provider_account AS account ON account.id = repository.provider_account_id
    WHERE account.provider_kind = 'gitlab'
);
