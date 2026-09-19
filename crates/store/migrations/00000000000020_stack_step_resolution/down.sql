-- see NGG-403: SQLite refuses DROP COLUMN on a column named in a CHECK
-- constraint, so the revert rebuilds the table and carries every step over.
PRAGMA defer_foreign_keys = ON;

CREATE TABLE stack_operation_step_new (
    operation_id TEXT NOT NULL REFERENCES stack_operation(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    branch_name TEXT NOT NULL CHECK (length(branch_name) > 0),
    action_json TEXT NOT NULL CHECK (length(action_json) > 0),
    state TEXT NOT NULL CHECK (
        state IN ('pending', 'applied', 'failed', 'rolled_back', 'skipped')
    ),
    PRIMARY KEY (operation_id, ordinal)
) STRICT;

INSERT INTO stack_operation_step_new (operation_id, ordinal, branch_name, action_json, state)
SELECT operation_id, ordinal, branch_name, action_json, state FROM stack_operation_step;

DROP TABLE stack_operation_step;

ALTER TABLE stack_operation_step_new RENAME TO stack_operation_step;
