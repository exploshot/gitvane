ALTER TABLE pull_request ADD COLUMN changes_count BIGINT;
ALTER TABLE pull_request ADD COLUMN facts_refreshed_at BIGINT;
ALTER TABLE pull_request ADD COLUMN head_ref_name TEXT;
ALTER TABLE pull_request ADD COLUMN base_ref_name TEXT;
CREATE INDEX pull_request_pending_fact_refresh_idx ON pull_request(provider_repository_id, facts_refreshed_at);
UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('stackedOnMyBranches', (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))))
WHERE name = 'Stacked on my branches'
  AND updated_at = 0
  AND validated_filter_json = '{"and":[{"state":"open"},{"isStacked":true}]}'
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id AND login IS NOT NULL);
UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('assignee', (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))))
WHERE name = 'Assigned to me'
  AND updated_at = 0
  AND CASE WHEN json_valid(validated_filter_json) THEN json_extract(validated_filter_json, '$.and[1].assignee') ELSE NULL END = (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id AND login IS NOT NULL);
UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('reviewRequested', (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))))
WHERE name = 'Review requested'
  AND updated_at = 0
  AND CASE WHEN json_valid(validated_filter_json) THEN json_extract(validated_filter_json, '$.and[1].reviewRequested') ELSE NULL END = (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
  AND EXISTS (SELECT 1 FROM provider_account WHERE id = saved_pr_view.provider_account_id AND login IS NOT NULL);
