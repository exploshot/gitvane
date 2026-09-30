UPDATE saved_pr_view
SET validated_filter_json = '{"and":[{"state":"open"},{"assignee":"@me"}]}'
WHERE name = 'Assigned to me' AND updated_at = 0 AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_type(validated_filter_json, '$.and[1].assignee') = 'text'
    AND json_array_length(validated_filter_json, '$.and') = 2
  ELSE 0 END;

UPDATE saved_pr_view
SET validated_filter_json = '{"and":[{"state":"open"},{"reviewRequested":"@me"}]}'
WHERE name = 'Review requested' AND updated_at = 0 AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_type(validated_filter_json, '$.and[1].reviewRequested') = 'text'
    AND json_array_length(validated_filter_json, '$.and') = 2
  ELSE 0 END;

UPDATE saved_pr_view
SET validated_filter_json = '{"and":[{"state":"open"},{"stackedOnMyBranches":"@me"}]}'
WHERE name = 'Stacked on my branches' AND updated_at = 0 AND substr(id, 1, 16) = '0000000000000000'
  AND CASE WHEN json_valid(validated_filter_json) THEN
    json_extract(validated_filter_json, '$.and[0].state') = 'open'
    AND json_array_length(validated_filter_json, '$.and') = 2
    AND (json_type(validated_filter_json, '$.and[1].stackedOnMyBranches') = 'text'
      OR json_extract(validated_filter_json, '$.and[1].isStacked') = 1)
  ELSE 0 END;
