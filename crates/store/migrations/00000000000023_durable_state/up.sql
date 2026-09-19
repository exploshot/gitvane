CREATE TABLE durable_app_settings (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_workspace_session (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_worktree_view_state (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_provider_profiles (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_authorized_repositories (
    grantee TEXT NOT NULL CHECK (grantee IN ('gui', 'cli')),
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (grantee, record_key)
);

CREATE TABLE durable_remote_deployment_consent (
    grantee TEXT NOT NULL CHECK (grantee IN ('gui', 'cli')),
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (grantee, record_key)
);

CREATE TABLE durable_repository_configuration (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_account_registry (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_tracker_connections (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_tracker_bindings (
    record_key TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (record_key)
);

CREATE TABLE durable_import_completion (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    migration_id TEXT NOT NULL CHECK (migration_id IN ('redb-durable-v12', 'fresh-durable-v12')),
    source_path TEXT NOT NULL,
    source_version INTEGER NOT NULL CHECK (source_version IN (0, 11)),
    imported_counts TEXT NOT NULL
);
