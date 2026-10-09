CREATE TABLE preview_vm_ownership (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    session_id TEXT NOT NULL,
    share_path TEXT NOT NULL,
    scratch_path TEXT NOT NULL,
    process_identity TEXT,
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;
