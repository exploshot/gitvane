UPDATE saved_pr_view
SET validated_filter_json = json_set(validated_filter_json, '$.and[1].assignee', (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id))
WHERE name = 'Assigned to me' AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"assignee":"@me"}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id);

UPDATE saved_pr_view
SET validated_filter_json = json_set(validated_filter_json, '$.and[1].reviewRequested', (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id))
WHERE name = 'Review requested' AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"reviewRequested":"@me"}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id);

UPDATE saved_pr_view
SET validated_filter_json = json_set(validated_filter_json, '$.and[1].stackedOnMyBranches', (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id))
WHERE name = 'Stacked on my branches' AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"stackedOnMyBranches":"@me"}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id);
