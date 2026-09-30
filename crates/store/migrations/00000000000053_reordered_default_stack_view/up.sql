UPDATE saved_pr_view
SET validated_filter_json = json_object('and', json_array(json_object('state', 'open'), json_object('stackedOnMyBranches', '@me')))
WHERE name = 'Stacked on my branches'
  AND substr(id, 1, 16) = '0000000000000000'
  AND validated_filter_json = '{"and":[{"state":"open"},{"isStacked":true}]}'
  AND provider_account_id IS NOT NULL;
