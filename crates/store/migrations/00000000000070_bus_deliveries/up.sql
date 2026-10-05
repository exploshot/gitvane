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

CREATE TABLE bus_clock_state (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    last_seen_ms INTEGER NOT NULL
);

INSERT INTO bus_clock_state (singleton, last_seen_ms) VALUES (1, 0);
