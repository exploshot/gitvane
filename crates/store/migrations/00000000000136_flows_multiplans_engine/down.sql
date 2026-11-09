CREATE TABLE flow_definitions (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    draft_json TEXT NOT NULL,
    latest_version INTEGER NOT NULL DEFAULT 0 CHECK (latest_version >= 0)
);

CREATE TABLE flow_versions (
    flow_id TEXT NOT NULL REFERENCES flow_definitions(id),
    number INTEGER NOT NULL CHECK (number > 0),
    definition_json TEXT NOT NULL,
    PRIMARY KEY (flow_id, number)
);

CREATE TRIGGER flow_versions_immutable_update BEFORE UPDATE ON flow_versions
BEGIN SELECT RAISE(ABORT, 'saved flow versions are immutable'); END;

CREATE TRIGGER flow_versions_immutable_delete BEFORE DELETE ON flow_versions
BEGIN SELECT RAISE(ABORT, 'saved flow versions are immutable'); END;

CREATE TABLE flow_simulations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    flow_id TEXT NOT NULL REFERENCES flow_definitions(id),
    simulation_json TEXT NOT NULL
);

CREATE INDEX flow_simulations_flow_id ON flow_simulations(flow_id, id);

CREATE TABLE flow_executions (
    id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL REFERENCES flow_definitions(id),
    created_at_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0),
    execution_json TEXT NOT NULL
);

CREATE INDEX flow_executions_flow_id ON flow_executions(flow_id, created_at_ms DESC, id DESC);

CREATE TABLE flow_execution_agent_runs (
    run_id TEXT PRIMARY KEY NOT NULL,
    execution_id TEXT NOT NULL REFERENCES flow_executions(id)
);

CREATE INDEX flow_execution_agent_runs_execution_id ON flow_execution_agent_runs(execution_id);

CREATE TABLE multiplan (
    id TEXT NOT NULL PRIMARY KEY,
    title TEXT NOT NULL CHECK (length(title) > 0),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    content_hash TEXT NOT NULL,
    repository_ids_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms),
    agent_questions_enabled INTEGER NOT NULL DEFAULT 0 CHECK (agent_questions_enabled IN (0, 1))
) STRICT;

CREATE TABLE multiplan_group (
    id TEXT NOT NULL PRIMARY KEY,
    multiplan_id TEXT NOT NULL REFERENCES multiplan(id) ON DELETE CASCADE,
    label TEXT NOT NULL CHECK (length(label) > 0),
    sort_order INTEGER NOT NULL CHECK (sort_order >= 0)
) STRICT;

CREATE TABLE multiplan_pr (
    id TEXT NOT NULL PRIMARY KEY,
    multiplan_id TEXT NOT NULL REFERENCES multiplan(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    provider_account_id TEXT,
    repository_remote_id TEXT,
    remote_pull_request_id TEXT,
    local_branch_ref TEXT,
    repository_id TEXT NOT NULL,
    group_id TEXT NOT NULL REFERENCES multiplan_group(id) ON DELETE CASCADE,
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

CREATE TABLE multiplan_dependency (
    multiplan_id TEXT NOT NULL REFERENCES multiplan(id) ON DELETE CASCADE,
    from_pr_id TEXT NOT NULL REFERENCES multiplan_pr(id) ON DELETE CASCADE,
    to_pr_id TEXT NOT NULL REFERENCES multiplan_pr(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('stack', 'production', 'relates')),
    evidence TEXT,
    id TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (multiplan_id, from_pr_id, to_pr_id, kind),
    CHECK (from_pr_id <> to_pr_id)
) STRICT;

CREATE TABLE multiplan_question (
    id TEXT NOT NULL PRIMARY KEY,
    multiplan_id TEXT NOT NULL REFERENCES multiplan(id) ON DELETE CASCADE,
    pr_id TEXT REFERENCES multiplan_pr(id) ON DELETE CASCADE,
    prompt TEXT NOT NULL,
    options_json TEXT NOT NULL,
    recommended_option_id TEXT,
    recommendation_note TEXT,
    required INTEGER NOT NULL CHECK (required IN (0, 1)),
    content_hash TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('rule', 'manual', 'agent')),
    rule_id TEXT,
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'suggested', 'answered', 'withdrawn'))
) STRICT;

CREATE TABLE multiplan_decision (
    question_id TEXT NOT NULL PRIMARY KEY REFERENCES multiplan_question(id) ON DELETE CASCADE,
    option_id TEXT NOT NULL,
    note TEXT,
    answered_by TEXT NOT NULL,
    answered_at_ms INTEGER NOT NULL CHECK (answered_at_ms >= 0),
    question_content_hash TEXT NOT NULL
) STRICT;

CREATE TABLE multiplan_approval (
    pr_id TEXT NOT NULL PRIMARY KEY REFERENCES multiplan_pr(id) ON DELETE CASCADE,
    approved_content_hash TEXT NOT NULL,
    approved_by TEXT NOT NULL,
    approved_at_ms INTEGER NOT NULL CHECK (approved_at_ms >= 0),
    decisions_json TEXT NOT NULL
) STRICT;

CREATE TABLE multiplan_read_mark (
    pr_id TEXT NOT NULL REFERENCES multiplan_pr(id) ON DELETE CASCADE,
    read_content_hash TEXT NOT NULL,
    read_by TEXT NOT NULL,
    read_at_ms INTEGER NOT NULL CHECK (read_at_ms >= 0),
    PRIMARY KEY (pr_id, read_by)
) STRICT;

CREATE TABLE multiplan_build_window (
    multiplan_id TEXT NOT NULL PRIMARY KEY REFERENCES multiplan(id) ON DELETE CASCADE,
    zone TEXT NOT NULL,
    local_start TEXT NOT NULL,
    local_end TEXT,
    days_json TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
) STRICT;

CREATE UNIQUE INDEX multiplan_dependency_id_unique ON multiplan_dependency(id);
