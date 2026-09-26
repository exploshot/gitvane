CREATE TABLE stack_operation_restore_edge (
    operation_id TEXT NOT NULL REFERENCES stack_operation(id) ON DELETE CASCADE,
    child_branch TEXT NOT NULL CHECK (length(child_branch) > 0),
    parent_branch TEXT NOT NULL CHECK (length(parent_branch) > 0),
    fork_oid TEXT NOT NULL CHECK (length(fork_oid) > 0),
    is_primary INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
    PRIMARY KEY (operation_id, child_branch, parent_branch),
    CHECK (child_branch <> parent_branch)
) STRICT;
