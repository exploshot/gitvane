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
UPDATE programme_approval SET decisions_json = '[]';
