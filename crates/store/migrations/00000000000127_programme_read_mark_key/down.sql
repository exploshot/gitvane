CREATE TABLE programme_read_mark_previous (
    pr_id TEXT NOT NULL PRIMARY KEY REFERENCES programme_pr(id) ON DELETE CASCADE,
    read_content_hash TEXT NOT NULL,
    read_by TEXT NOT NULL,
    read_at_ms INTEGER NOT NULL CHECK (read_at_ms >= 0)
) STRICT;

INSERT INTO programme_read_mark_previous (pr_id, read_content_hash, read_by, read_at_ms)
SELECT mark.pr_id, mark.read_content_hash, mark.read_by, mark.read_at_ms
FROM programme_read_mark AS mark
WHERE NOT EXISTS (
    SELECT 1 FROM programme_read_mark AS newer
    WHERE newer.pr_id = mark.pr_id
      AND (newer.read_at_ms > mark.read_at_ms
           OR (newer.read_at_ms = mark.read_at_ms AND newer.read_by > mark.read_by))
);

DROP TABLE programme_read_mark;
ALTER TABLE programme_read_mark_previous RENAME TO programme_read_mark;
