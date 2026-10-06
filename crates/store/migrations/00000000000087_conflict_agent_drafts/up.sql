CREATE TABLE conflict_agent_drafts (
    run_id TEXT PRIMARY KEY NOT NULL,
    repository_identity TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    branch_name TEXT NOT NULL,
    bundle_json TEXT NOT NULL,
    proposal_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'accepted', 'discarded'))
) STRICT;

CREATE INDEX conflict_agent_drafts_scope
    ON conflict_agent_drafts(repository_identity, operation_id, branch_name, state);
