CREATE TABLE local_pull_request_projection_next (
    generation INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    repository_identity TEXT NOT NULL,
    local_pull_request_id TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('open', 'closed')),
    base_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    revision_oid TEXT NOT NULL,
    projected_at INTEGER NOT NULL,
    UNIQUE (repository_identity, local_pull_request_id),
    CHECK (length(repository_identity) BETWEEN 1 AND 4096),
    CHECK (length(local_pull_request_id) BETWEEN 1 AND 4096),
    CHECK (length(title) BETWEEN 1 AND 65536),
    CHECK (length(base_oid) BETWEEN 1 AND 4096),
    CHECK (length(head_oid) BETWEEN 1 AND 4096),
    CHECK (length(revision_oid) BETWEEN 1 AND 4096)
) STRICT;
INSERT INTO local_pull_request_projection_next
    (repository_identity, local_pull_request_id, title, state, base_oid, head_oid,
     revision, revision_oid, projected_at)
SELECT repository_identity, local_pull_request_id, title, state, base_oid, head_oid,
       revision, revision_oid, projected_at
FROM local_pull_request_projection;
DROP TABLE local_pull_request_projection;
ALTER TABLE local_pull_request_projection_next RENAME TO local_pull_request_projection;
