ALTER TABLE programme_dependency ADD COLUMN id TEXT NOT NULL DEFAULT '';
UPDATE programme_dependency
SET id = 'edge:' || rowid;
CREATE UNIQUE INDEX programme_dependency_id_unique ON programme_dependency(id);

ALTER TABLE programme_approval RENAME COLUMN decision_ids_json TO decisions_json;
CREATE TEMP TABLE programme_approval_migration_guard (
    valid INTEGER NOT NULL CHECK (valid = 1)
);
INSERT INTO programme_approval_migration_guard (valid)
SELECT NOT EXISTS (
    SELECT 1
    FROM programme_approval AS approval,
         json_each(approval.decisions_json) AS binding
    WHERE binding.type <> 'text'
);
DROP TABLE programme_approval_migration_guard;
UPDATE programme_approval
SET approved_content_hash = 'invalidated:' || approved_content_hash
WHERE approved_content_hash NOT LIKE 'invalidated:%'
  AND EXISTS (
    SELECT 1
    FROM json_each(programme_approval.decisions_json) AS binding
    LEFT JOIN programme_decision AS decision ON decision.question_id = binding.value
    WHERE decision.question_id IS NULL
       OR decision.answered_at_ms > programme_approval.approved_at_ms
);
UPDATE programme_approval
SET decisions_json = (
    SELECT json_group_array(json_object(
        'questionId', decision.question_id,
        'optionId', decision.option_id,
        'note', decision.note,
        'questionContentHash', decision.question_content_hash
    ))
    FROM json_each(programme_approval.decisions_json) AS binding
    JOIN programme_decision AS decision ON decision.question_id = binding.value
    WHERE decision.answered_at_ms <= programme_approval.approved_at_ms
);
