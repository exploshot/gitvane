CREATE TABLE bus_principals (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('agent_run', 'agent_session', 'human', 'review_thread')),
    run_id TEXT REFERENCES agent_runs(run_id),
    session_id TEXT,
    repository_id TEXT,
    owner_instance TEXT,
    owner_fence INTEGER NOT NULL DEFAULT 0 CHECK (owner_fence >= 0),
    created_at_ms INTEGER NOT NULL,
    retired_at_ms INTEGER,
    CHECK (retired_at_ms IS NULL OR retired_at_ms >= created_at_ms)
);
CREATE UNIQUE INDEX bus_principals_current_session
    ON bus_principals(run_id, session_id)
    WHERE kind = 'agent_session' AND retired_at_ms IS NULL;
CREATE INDEX bus_principals_run ON bus_principals(run_id);
CREATE TABLE bus_mailboxes (
    principal_id TEXT PRIMARY KEY NOT NULL REFERENCES bus_principals(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('accept', 'hold', 'refuse')),
    pending_cap INTEGER NOT NULL CHECK (pending_cap > 0),
    changed_at_ms INTEGER NOT NULL
, revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0 AND typeof(revision) = 'integer'));
CREATE TABLE bus_grants (
    sender_id TEXT NOT NULL REFERENCES bus_principals(id) ON DELETE CASCADE,
    recipient_id TEXT NOT NULL REFERENCES bus_principals(id) ON DELETE CASCADE,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('run_group', 'repository', 'thread', 'human')),
    scope_id TEXT NOT NULL,
    expires_at_ms INTEGER,
    PRIMARY KEY (sender_id, recipient_id, scope_kind, scope_id)
);
CREATE INDEX bus_grants_recipient ON bus_grants(recipient_id, sender_id);
CREATE TABLE bus_threads (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('handoff', 'question', 'review', 'note')),
    repository_id TEXT,
    review_ref TEXT,
    created_at_ms INTEGER NOT NULL,
    closed_at_ms INTEGER,
    CHECK (closed_at_ms IS NULL OR closed_at_ms >= created_at_ms)
);
CREATE TABLE bus_messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    id TEXT NOT NULL UNIQUE,
    thread_id TEXT NOT NULL REFERENCES bus_threads(id) ON DELETE RESTRICT,
    sender_id TEXT NOT NULL REFERENCES bus_principals(id) ON DELETE RESTRICT,
    provenance TEXT NOT NULL CHECK (provenance IN ('agent', 'human', 'review_bridge')),
    kind TEXT NOT NULL CHECK (kind IN ('note', 'question', 'answer', 'handoff', 'review_request', 'review_reply')),
    body TEXT NOT NULL,
    body_digest TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    parent_message_id TEXT REFERENCES bus_messages(id),
    hop_count INTEGER NOT NULL CHECK (hop_count >= 0),
    sent_at_ms INTEGER NOT NULL,
    UNIQUE (sender_id, idempotency_key)
);
CREATE INDEX bus_messages_retention_children ON bus_messages(parent_message_id);
CREATE INDEX bus_messages_retention_scan ON bus_messages(sent_at_ms, seq);
CREATE INDEX bus_messages_thread_seq ON bus_messages(thread_id, seq);
CREATE TABLE bus_deliveries (
    id TEXT PRIMARY KEY NOT NULL,
    message_id TEXT NOT NULL REFERENCES bus_messages(id) ON DELETE CASCADE,
    message_seq INTEGER NOT NULL,
    recipient_id TEXT NOT NULL REFERENCES bus_principals(id) ON DELETE RESTRICT,
    state TEXT NOT NULL CHECK (state IN ('pending', 'held', 'leased', 'acked', 'dead', 'refused')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    claim_generation INTEGER NOT NULL DEFAULT 0 CHECK (claim_generation >= 0),
    lease_owner TEXT,
    lease_fence INTEGER,
    claimed_at_ms INTEGER,
    leased_until_ms INTEGER,
    acked_at_ms INTEGER,
    refusal_reason TEXT,
    UNIQUE (message_id, recipient_id),
    CHECK ((state = 'leased') = (lease_owner IS NOT NULL AND lease_fence IS NOT NULL AND claimed_at_ms IS NOT NULL AND leased_until_ms IS NOT NULL))
);
CREATE INDEX bus_deliveries_claim ON bus_deliveries(recipient_id, state, message_seq);
CREATE INDEX bus_deliveries_expiry ON bus_deliveries(state, leased_until_ms);
CREATE INDEX bus_deliveries_message ON bus_deliveries(message_id);
CREATE INDEX bus_deliveries_retention_scan ON bus_deliveries(message_id, id);
CREATE TABLE bus_clock_state (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    last_seen_ms INTEGER NOT NULL
);
CREATE TABLE bus_retention_cursor (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    sent_at_ms INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    high_water_sent_at_ms INTEGER,
    high_water_seq INTEGER,
    receipt_message_id TEXT,
    receipt_id TEXT,
    receipt_phase TEXT CHECK (receipt_phase IN ('scan', 'delete')),
    receipt_eligible INTEGER NOT NULL DEFAULT 1 CHECK (receipt_eligible IN (0, 1)),
    CHECK ((receipt_message_id IS NULL AND receipt_phase IS NULL AND receipt_id IS NULL)
        OR (receipt_message_id IS NOT NULL AND receipt_phase IS NOT NULL))
);
CREATE TABLE agent_run_inbox_wakes (
    run_id TEXT NOT NULL REFERENCES agent_runs(run_id) ON DELETE CASCADE,
    delivery_id TEXT NOT NULL REFERENCES bus_deliveries(id) ON DELETE CASCADE,
    wake_revision INTEGER NOT NULL CHECK (wake_revision >= 0),
    PRIMARY KEY (run_id, delivery_id)
);
