ALTER TABLE bus_mailboxes ADD COLUMN revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0 AND typeof(revision) = 'integer');
