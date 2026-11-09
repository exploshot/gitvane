CREATE TABLE review_mark_head (
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    provider_repository_id TEXT NOT NULL REFERENCES provider_repository(id) ON DELETE CASCADE,
    pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE CASCADE,
    current_head_oid TEXT NOT NULL,
    previous_head_oid TEXT,
    PRIMARY KEY (provider_account_id, provider_repository_id, pull_request_id),
    CHECK (length(current_head_oid) BETWEEN 1 AND 64),
    CHECK (previous_head_oid IS NULL OR length(previous_head_oid) BETWEEN 1 AND 64)
) STRICT;

CREATE TABLE review_mark (
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    provider_repository_id TEXT NOT NULL REFERENCES provider_repository(id) ON DELETE CASCADE,
    pull_request_id TEXT NOT NULL REFERENCES pull_request(id) ON DELETE CASCADE,
    head_oid TEXT NOT NULL,
    node_kind TEXT NOT NULL CHECK (node_kind IN ('file', 'section')),
    file_id TEXT NOT NULL,
    section_id TEXT NOT NULL,
    content_anchor TEXT CHECK (content_anchor IS NULL OR length(content_anchor) = 64),
    PRIMARY KEY (provider_account_id, provider_repository_id, pull_request_id, head_oid, node_kind, file_id, section_id),
    CHECK (length(head_oid) BETWEEN 1 AND 64),
    CHECK (length(file_id) BETWEEN 1 AND 256),
    CHECK (length(section_id) <= 256),
    CHECK ((node_kind = 'file' AND section_id = '') OR (node_kind = 'section' AND length(section_id) > 0))
) STRICT;

CREATE TRIGGER review_mark_head_advanced AFTER UPDATE OF head_oid ON pull_request
WHEN OLD.head_oid <> NEW.head_oid
BEGIN
    UPDATE review_mark_head
    SET previous_head_oid = current_head_oid, current_head_oid = NEW.head_oid
    WHERE pull_request_id = NEW.id;
    DELETE FROM review_mark
    WHERE pull_request_id = NEW.id
      AND head_oid NOT IN (
          SELECT current_head_oid FROM review_mark_head WHERE pull_request_id = NEW.id
          UNION
          SELECT previous_head_oid FROM review_mark_head
          WHERE pull_request_id = NEW.id AND previous_head_oid IS NOT NULL
      );
END;
