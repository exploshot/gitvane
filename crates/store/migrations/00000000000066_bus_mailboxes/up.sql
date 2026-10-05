CREATE TABLE bus_mailboxes (
    principal_id TEXT PRIMARY KEY NOT NULL REFERENCES bus_principals(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('accept', 'hold', 'refuse')),
    pending_cap INTEGER NOT NULL CHECK (pending_cap > 0),
    changed_at_ms INTEGER NOT NULL
);
