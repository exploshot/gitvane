-- see NGG-339: reviewer rows are derived cache data owned by the pull request,
-- so the natural key is the primary key and a sync replaces the whole set.
CREATE TABLE pull_request_reviewer (
    pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE CASCADE,
    reviewer_kind TEXT NOT NULL CHECK (reviewer_kind IN ('user', 'team')),
    reviewer_login TEXT NOT NULL,
    review_state TEXT NOT NULL CHECK (
        review_state IN (
            'requested',
            'approved',
            'changes_requested',
            'commented',
            'pending',
            'dismissed'
        )
    ),
    PRIMARY KEY (pull_request_id, reviewer_kind, reviewer_login)
) STRICT;

CREATE INDEX pull_request_reviewer_login ON pull_request_reviewer(reviewer_login);
