UPDATE saved_pr_view
SET validated_filter_json = json_set(validated_filter_json, '$.and[1].assignee', '@me')
WHERE name = 'Assigned to me' AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_array_length(validated_filter_json, '$.and') = 2
    AND (json_extract(validated_filter_json, '$.and[1].assignee') =
      (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
    OR json_extract(validated_filter_json, '$.and[1].assignee') =
      (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))
  ELSE 0 END;

UPDATE saved_pr_view
SET validated_filter_json = json_set(validated_filter_json, '$.and[1].reviewRequested', '@me')
WHERE name = 'Review requested' AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_array_length(validated_filter_json, '$.and') = 2
    AND (json_extract(validated_filter_json, '$.and[1].reviewRequested') =
      (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
    OR json_extract(validated_filter_json, '$.and[1].reviewRequested') =
      (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))
  ELSE 0 END;

UPDATE saved_pr_view
SET validated_filter_json = json_set(validated_filter_json, '$.and[1].stackedOnMyBranches', '@me')
WHERE name = 'Stacked on my branches' AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_array_length(validated_filter_json, '$.and') = 2
    AND (json_extract(validated_filter_json, '$.and[1].stackedOnMyBranches') =
      (SELECT remote_account_id FROM provider_account WHERE id = saved_pr_view.provider_account_id)
    OR json_extract(validated_filter_json, '$.and[1].stackedOnMyBranches') =
      (SELECT login FROM provider_account WHERE id = saved_pr_view.provider_account_id))
  ELSE 0 END;
