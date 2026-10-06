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

CREATE INDEX bus_messages_thread_seq ON bus_messages(thread_id, seq);
