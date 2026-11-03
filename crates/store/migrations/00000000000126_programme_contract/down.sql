ALTER TABLE programme_approval RENAME COLUMN decisions_json TO decision_ids_json;
UPDATE programme_approval SET decision_ids_json = '[]';

ALTER TABLE programme_question DROP COLUMN state;
ALTER TABLE programme_question DROP COLUMN rule_id;
ALTER TABLE programme_question DROP COLUMN source;

DROP INDEX programme_dependency_id_unique;
ALTER TABLE programme_dependency DROP COLUMN id;
