CREATE TABLE stack_frozen_branch (
    stack_id TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    PRIMARY KEY (stack_id, branch_name),
    FOREIGN KEY (stack_id, branch_name)
        REFERENCES stack_node(stack_id, branch_name) ON DELETE CASCADE
) STRICT;
