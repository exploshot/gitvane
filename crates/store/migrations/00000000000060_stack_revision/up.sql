CREATE TABLE stack_revision (
    repository_identity TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

INSERT INTO stack_revision (repository_identity, revision)
SELECT repository_identity, 0 FROM stack GROUP BY repository_identity;

CREATE TRIGGER stack_revision_insert AFTER INSERT ON stack
BEGIN
    INSERT INTO stack_revision (repository_identity, revision)
    VALUES (NEW.repository_identity, 1)
    ON CONFLICT(repository_identity) DO UPDATE SET revision = revision + 1;
END;

CREATE TRIGGER stack_revision_update AFTER UPDATE ON stack
BEGIN
    INSERT INTO stack_revision (repository_identity, revision)
    VALUES (NEW.repository_identity, 1)
    ON CONFLICT(repository_identity) DO UPDATE SET revision = revision + 1;
END;

CREATE TRIGGER stack_revision_delete AFTER DELETE ON stack
BEGIN
    INSERT INTO stack_revision (repository_identity, revision)
    VALUES (OLD.repository_identity, 1)
    ON CONFLICT(repository_identity) DO UPDATE SET revision = revision + 1;
END;
