-- see NGG-403: a step journalled before this column existed has no recorded
-- resolution tier, so legacy rows stay NULL rather than claim a cherry-pick.
ALTER TABLE stack_operation_step ADD COLUMN resolution TEXT CHECK (
    resolution IS NULL OR resolution IN ('cherry_pick', 'synthetic_anchor')
);
