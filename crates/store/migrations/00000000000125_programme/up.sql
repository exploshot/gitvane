CREATE TABLE programme (
    id TEXT NOT NULL PRIMARY KEY,
    title TEXT NOT NULL CHECK (length(title) > 0),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    content_hash TEXT NOT NULL,
    repository_ids_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
) STRICT;

CREATE TABLE programme_group (
    id TEXT NOT NULL PRIMARY KEY,
    programme_id TEXT NOT NULL REFERENCES programme(id) ON DELETE CASCADE,
    label TEXT NOT NULL CHECK (length(label) > 0),
    sort_order INTEGER NOT NULL CHECK (sort_order >= 0)
) STRICT;

CREATE TABLE programme_pr (
    id TEXT NOT NULL PRIMARY KEY,
    programme_id TEXT NOT NULL REFERENCES programme(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    provider_account_id TEXT,
    repository_remote_id TEXT,
    remote_pull_request_id TEXT,
    local_branch_ref TEXT,
    repository_id TEXT NOT NULL,
    group_id TEXT NOT NULL REFERENCES programme_group(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    stack_id TEXT,
    stack_position INTEGER,
    status TEXT NOT NULL CHECK (status IN ('not-started', 'waits-you', 'needs-fix', 'ready-merge', 'in-progress', 'merged')),
    ci TEXT NOT NULL CHECK (ci IN ('green', 'red', 'running', 'flaky', 'unknown')),
    content_hash TEXT NOT NULL,
    steps_json TEXT NOT NULL,
    verify_checks_json TEXT NOT NULL,
    size TEXT NOT NULL CHECK (size IN ('S', 'M', 'L')),
    estimated_minutes INTEGER CHECK (estimated_minutes >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    CHECK ((provider_account_id IS NOT NULL AND repository_remote_id IS NOT NULL AND remote_pull_request_id IS NOT NULL AND local_branch_ref IS NULL) OR (provider_account_id IS NULL AND repository_remote_id IS NULL AND remote_pull_request_id IS NULL AND local_branch_ref IS NOT NULL))
) STRICT;

CREATE TABLE programme_dependency (
    programme_id TEXT NOT NULL REFERENCES programme(id) ON DELETE CASCADE,
    from_pr_id TEXT NOT NULL REFERENCES programme_pr(id) ON DELETE CASCADE,
    to_pr_id TEXT NOT NULL REFERENCES programme_pr(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('stack', 'production', 'relates')),
    evidence TEXT,
    PRIMARY KEY (programme_id, from_pr_id, to_pr_id, kind),
    CHECK (from_pr_id <> to_pr_id)
) STRICT;

CREATE TABLE programme_question (
    id TEXT NOT NULL PRIMARY KEY,
    programme_id TEXT NOT NULL REFERENCES programme(id) ON DELETE CASCADE,
    pr_id TEXT REFERENCES programme_pr(id) ON DELETE CASCADE,
    prompt TEXT NOT NULL,
    options_json TEXT NOT NULL,
    recommended_option_id TEXT,
    recommendation_note TEXT,
    required INTEGER NOT NULL CHECK (required IN (0, 1)),
    content_hash TEXT NOT NULL
) STRICT;

CREATE TABLE programme_decision (
    question_id TEXT NOT NULL PRIMARY KEY REFERENCES programme_question(id) ON DELETE CASCADE,
    option_id TEXT NOT NULL,
    note TEXT,
    answered_by TEXT NOT NULL,
    answered_at_ms INTEGER NOT NULL CHECK (answered_at_ms >= 0),
    question_content_hash TEXT NOT NULL
) STRICT;

CREATE TABLE programme_approval (
    pr_id TEXT NOT NULL PRIMARY KEY REFERENCES programme_pr(id) ON DELETE CASCADE,
    approved_content_hash TEXT NOT NULL,
    approved_by TEXT NOT NULL,
    approved_at_ms INTEGER NOT NULL CHECK (approved_at_ms >= 0),
    decision_ids_json TEXT NOT NULL
) STRICT;

CREATE TABLE programme_read_mark (
    pr_id TEXT NOT NULL REFERENCES programme_pr(id) ON DELETE CASCADE,
    read_content_hash TEXT NOT NULL,
    read_by TEXT NOT NULL,
    read_at_ms INTEGER NOT NULL CHECK (read_at_ms >= 0),
    PRIMARY KEY (pr_id, read_by)
) STRICT;

CREATE TABLE programme_build_window (
    programme_id TEXT NOT NULL PRIMARY KEY REFERENCES programme(id) ON DELETE CASCADE,
    zone TEXT NOT NULL,
    local_start TEXT NOT NULL,
    local_end TEXT,
    days_json TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
) STRICT;
