UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('assignee', (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))))
WHERE name = 'Assigned to me' AND updated_at = 0 AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"assignee":"@me"}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id AND login IS NOT NULL);

UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('reviewRequested', (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))))
WHERE name = 'Review requested' AND updated_at = 0 AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"reviewRequested":"@me"}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id AND login IS NOT NULL);

UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('stackedOnMyBranches', (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))))
WHERE name = 'Stacked on my branches' AND updated_at = 0 AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"stackedOnMyBranches":"@me"}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id AND login IS NOT NULL);
