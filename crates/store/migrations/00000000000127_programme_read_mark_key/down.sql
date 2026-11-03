CREATE TABLE programme_read_mark_previous (
    pr_id TEXT NOT NULL PRIMARY KEY REFERENCES programme_pr(id) ON DELETE CASCADE,
    read_content_hash TEXT NOT NULL,
    read_by TEXT NOT NULL,
    read_at_ms INTEGER NOT NULL CHECK (read_at_ms >= 0)
) STRICT;

INSERT INTO programme_read_mark_previous (pr_id, read_content_hash, read_by, read_at_ms)
SELECT pr_id, read_content_hash, read_by, read_at_ms FROM programme_read_mark;

DROP TABLE programme_read_mark;
ALTER TABLE programme_read_mark_previous RENAME TO programme_read_mark;
