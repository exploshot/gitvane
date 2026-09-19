ALTER TABLE stack_operation_step ADD COLUMN action_version INTEGER NOT NULL DEFAULT 1 CHECK (
    action_version IN (1, 2)
);
