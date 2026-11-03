ALTER TABLE programme_approval RENAME COLUMN decisions_json TO decision_ids_json;
UPDATE programme_approval
SET decision_ids_json = (
    SELECT json_group_array(json_extract(binding.value, '$.questionId'))
    FROM json_each(programme_approval.decision_ids_json) AS binding
);

DROP INDEX programme_dependency_id_unique;
ALTER TABLE programme_dependency DROP COLUMN id;
