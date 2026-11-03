ALTER TABLE programme_dependency ADD COLUMN id TEXT NOT NULL DEFAULT '';
UPDATE programme_dependency
SET id = 'edge:' || rowid;
CREATE UNIQUE INDEX programme_dependency_id_unique ON programme_dependency(id);

ALTER TABLE programme_question ADD COLUMN source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('rule', 'manual', 'agent'));
ALTER TABLE programme_question ADD COLUMN rule_id TEXT;
ALTER TABLE programme_question ADD COLUMN state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'suggested', 'answered', 'withdrawn'));
UPDATE programme_question
SET state = 'answered'
WHERE EXISTS (SELECT 1 FROM programme_decision WHERE programme_decision.question_id = programme_question.id);

ALTER TABLE programme_approval RENAME COLUMN decision_ids_json TO decisions_json;
CREATE TEMP TABLE programme_approval_migration_guard (
    valid INTEGER NOT NULL CHECK (valid = 1)
);
INSERT INTO programme_approval_migration_guard (valid)
SELECT NOT EXISTS (
    SELECT 1
    FROM programme_approval AS approval,
         json_each(approval.decisions_json) AS binding
    LEFT JOIN programme_decision AS decision ON decision.question_id = binding.value
    WHERE binding.type <> 'text'
       OR decision.question_id IS NULL
       OR decision.answered_at_ms > approval.approved_at_ms
);
DROP TABLE programme_approval_migration_guard;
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
);
