CREATE INDEX bus_messages_retention_scan ON bus_messages(sent_at_ms, seq);
CREATE INDEX bus_messages_retention_children ON bus_messages(parent_message_id);

CREATE TABLE bus_retention_cursor (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    sent_at_ms INTEGER NOT NULL,
    seq INTEGER NOT NULL
);

INSERT INTO bus_retention_cursor (singleton, sent_at_ms, seq)
VALUES (1, -9223372036854775808, 0);
