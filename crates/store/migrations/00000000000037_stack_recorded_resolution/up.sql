CREATE TABLE stack_recorded_resolution (
    repository_identity TEXT NOT NULL CHECK (length(repository_identity) > 0),
    ancestor_tree_oid TEXT NOT NULL CHECK (length(ancestor_tree_oid) > 0),
    ours_tree_oid TEXT NOT NULL CHECK (length(ours_tree_oid) > 0),
    theirs_tree_oid TEXT NOT NULL CHECK (length(theirs_tree_oid) > 0),
    resolved_tree_oid TEXT NOT NULL CHECK (length(resolved_tree_oid) > 0),
    PRIMARY KEY (
        repository_identity,
        ancestor_tree_oid,
        ours_tree_oid,
        theirs_tree_oid
    )
) STRICT;
