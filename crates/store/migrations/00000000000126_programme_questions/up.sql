ALTER TABLE programme ADD COLUMN agent_questions_enabled INTEGER NOT NULL DEFAULT 0 CHECK (agent_questions_enabled IN (0, 1));
ALTER TABLE programme_question ADD COLUMN source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('rule', 'manual', 'agent'));
ALTER TABLE programme_question ADD COLUMN rule_id TEXT;
ALTER TABLE programme_question ADD COLUMN state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'suggested', 'answered', 'withdrawn'));
UPDATE programme_question SET state = 'answered' WHERE id IN (SELECT question_id FROM programme_decision);
