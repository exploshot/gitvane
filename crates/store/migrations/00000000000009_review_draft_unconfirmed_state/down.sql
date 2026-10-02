PRAGMA defer_foreign_keys = ON;

UPDATE review_draft SET state = 'drafting' WHERE state = 'unconfirmed';

CREATE TABLE draft_comment_carry (
    id TEXT NOT NULL,
    review_draft_id TEXT NOT NULL,
    path TEXT NOT NULL,
    side TEXT NOT NULL,
    line_start INTEGER NOT NULL,
    line_end INTEGER NOT NULL,
    context_hash TEXT NOT NULL,
    body TEXT NOT NULL,
    anchor_head_oid TEXT NOT NULL,
    anchor_state TEXT NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

INSERT INTO draft_comment_carry (
    id, review_draft_id, path, side, line_start, line_end,
    context_hash, body, anchor_head_oid, anchor_state, updated_at
)
SELECT
    id, review_draft_id, path, side, line_start, line_end,
    context_hash, body, anchor_head_oid, anchor_state, updated_at
FROM draft_comment;

CREATE TABLE review_draft_new (
    id TEXT PRIMARY KEY NOT NULL,
    pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE RESTRICT,
    local_repository_id TEXT NOT NULL REFERENCES repository(id) ON DELETE RESTRICT,
    worktree_id TEXT REFERENCES worktree(id) ON DELETE SET NULL,
    base_oid TEXT NOT NULL,
    head_oid TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('drafting', 'submitting', 'submitted', 'discarded')),
    verdict TEXT NOT NULL CHECK (
        verdict IN ('approved', 'changes_requested', 'commented', 'pending', 'dismissed')
    ),
    body TEXT NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

INSERT INTO review_draft_new (
    id, pull_request_id, local_repository_id, worktree_id,
    base_oid, head_oid, state, verdict, body, updated_at
)
SELECT
    id, pull_request_id, local_repository_id, worktree_id,
    base_oid, head_oid, state, verdict, body, updated_at
FROM review_draft;

DROP TABLE review_draft;

ALTER TABLE review_draft_new RENAME TO review_draft;

INSERT INTO draft_comment (
    id, review_draft_id, path, side, line_start, line_end,
    context_hash, body, anchor_head_oid, anchor_state, updated_at
)
SELECT
    id, review_draft_id, path, side, line_start, line_end,
    context_hash, body, anchor_head_oid, anchor_state, updated_at
FROM draft_comment_carry;

DROP TABLE draft_comment_carry;

CREATE INDEX review_draft_state_updated_at ON review_draft(state, updated_at);
CREATE INDEX review_draft_pull_request_id ON review_draft(pull_request_id);
