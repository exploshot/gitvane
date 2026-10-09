CREATE TABLE preview_mapping (
    repository_identity TEXT NOT NULL,
    provider_repository_id TEXT NOT NULL,
    pull_request_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation > 0),
    source_prefix TEXT NOT NULL,
    adapter_json TEXT NOT NULL,
    changed_paths_json TEXT NOT NULL,
    PRIMARY KEY (repository_identity, provider_repository_id, pull_request_id, revision)
) STRICT;
