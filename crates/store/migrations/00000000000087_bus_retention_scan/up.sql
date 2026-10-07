CREATE INDEX bus_messages_retention_scan ON bus_messages(sent_at_ms, seq);
CREATE INDEX bus_messages_retention_children ON bus_messages(parent_message_id);
CREATE INDEX bus_deliveries_retention_scan ON bus_deliveries(message_id, id);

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

INSERT INTO bus_retention_cursor (singleton, sent_at_ms, seq)
VALUES (1, -9223372036854775808, 0);
