CREATE TABLE pull_request_cache_revision (
    provider_repository_id TEXT PRIMARY KEY NOT NULL REFERENCES provider_repository(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

INSERT INTO pull_request_cache_revision (provider_repository_id, revision)
SELECT id, 0 FROM provider_repository;

CREATE TRIGGER pull_request_cache_revision_repository_insert
AFTER INSERT ON provider_repository
BEGIN
    INSERT INTO pull_request_cache_revision (provider_repository_id, revision)
    VALUES (NEW.id, 0);
END;

CREATE TRIGGER pull_request_cache_revision_insert
AFTER INSERT ON pull_request
BEGIN
    UPDATE pull_request_cache_revision SET revision = revision + 1
    WHERE provider_repository_id = NEW.provider_repository_id;
END;

CREATE TRIGGER pull_request_cache_revision_delete
AFTER DELETE ON pull_request
BEGIN
    UPDATE pull_request_cache_revision SET revision = revision + 1
    WHERE provider_repository_id = OLD.provider_repository_id;
END;

CREATE TRIGGER pull_request_cache_revision_update
AFTER UPDATE OF id, provider_repository_id, provider_updated_at ON pull_request
WHEN OLD.id IS NOT NEW.id
  OR OLD.provider_repository_id IS NOT NEW.provider_repository_id
  OR OLD.provider_updated_at IS NOT NEW.provider_updated_at
BEGIN
    UPDATE pull_request_cache_revision SET revision = revision + 1
    WHERE provider_repository_id = NEW.provider_repository_id;
    UPDATE pull_request_cache_revision SET revision = revision + 1
    WHERE provider_repository_id = OLD.provider_repository_id
      AND OLD.provider_repository_id IS NOT NEW.provider_repository_id;
END;
