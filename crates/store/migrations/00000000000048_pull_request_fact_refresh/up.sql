ALTER TABLE pull_request ADD COLUMN changes_count INTEGER;
ALTER TABLE pull_request ADD COLUMN facts_refreshed_at INTEGER;
ALTER TABLE pull_request ADD COLUMN head_ref_name TEXT;
ALTER TABLE pull_request ADD COLUMN base_ref_name TEXT;
CREATE INDEX pull_request_pending_fact_refresh_idx ON pull_request(provider_repository_id, facts_refreshed_at);
UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('stackedOnMyBranches', '@me')))
WHERE name = 'Stacked on my branches'
  AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"isStacked":true}]}'
  AND provider_account_id IS NOT NULL;
UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('assignee', '@me')))
WHERE name = 'Assigned to me'
  AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_array_length(validated_filter_json, '$.and') = 2
    AND json_extract(validated_filter_json, '$.and[1].assignee') =
      (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
  ELSE 0 END
  AND provider_account_id IS NOT NULL;
UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('reviewRequested', '@me')))
WHERE name = 'Review requested'
  AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_array_length(validated_filter_json, '$.and') = 2
    AND json_extract(validated_filter_json, '$.and[1].reviewRequested') =
      (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
  ELSE 0 END
  AND provider_account_id IS NOT NULL;
