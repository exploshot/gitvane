CREATE TABLE bus_grants (
    sender_id TEXT NOT NULL REFERENCES bus_principals(id) ON DELETE CASCADE,
    recipient_id TEXT NOT NULL REFERENCES bus_principals(id) ON DELETE CASCADE,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('run_group', 'repository', 'thread', 'human')),
    scope_id TEXT NOT NULL,
    expires_at_ms INTEGER,
    PRIMARY KEY (sender_id, recipient_id, scope_kind, scope_id)
);

CREATE INDEX bus_grants_recipient ON bus_grants(recipient_id, sender_id);
