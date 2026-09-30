ALTER TABLE pull_request ADD COLUMN provider_is_stacked BOOLEAN;
CREATE INDEX pull_request_stack_parent_idx
  ON pull_request(provider_repository_id, state, head_ref_name);

UPDATE pull_request
SET provider_is_stacked = 1
WHERE is_stacked = 1
  AND EXISTS (
    SELECT 1 FROM provider_repository AS repo
    JOIN provider_account AS account ON account.id = repo.provider_account_id
    WHERE repo.id = pull_request.provider_repository_id
      AND account.provider_kind = 'github'
  );

UPDATE pull_request AS child
SET is_stacked = CASE
  WHEN child.provider_is_stacked = 1 THEN 1
  WHEN child.base_ref_name IS NULL THEN child.provider_is_stacked
  WHEN EXISTS (
    SELECT 1 FROM pull_request AS parent
    WHERE parent.provider_repository_id = child.provider_repository_id
      AND parent.id <> child.id
      AND parent.state = 'open'
      AND parent.head_ref_name = child.base_ref_name
  ) THEN 1
  ELSE 0
END;
