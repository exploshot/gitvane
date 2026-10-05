CREATE TABLE bus_threads (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('handoff', 'question', 'review', 'note')),
    repository_id TEXT,
    review_ref TEXT,
    created_at_ms INTEGER NOT NULL,
    closed_at_ms INTEGER,
    CHECK (closed_at_ms IS NULL OR closed_at_ms >= created_at_ms)
);
