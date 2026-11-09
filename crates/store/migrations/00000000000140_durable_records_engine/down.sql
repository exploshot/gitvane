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

CREATE TABLE durable_repository_configuration (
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

CREATE TABLE repository_configuration_legacy_keys (
    record_key TEXT PRIMARY KEY NOT NULL,
    original_payload BLOB NOT NULL,
    upgraded_payload BLOB NOT NULL
) STRICT;

CREATE TRIGGER durable_app_settings_payload_limit_insert BEFORE INSERT ON durable_app_settings
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_app_settings_payload_limit_update BEFORE UPDATE ON durable_app_settings
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_workspace_session_payload_limit_insert BEFORE INSERT ON durable_workspace_session
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_workspace_session_payload_limit_update BEFORE UPDATE ON durable_workspace_session
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_worktree_view_state_payload_limit_insert BEFORE INSERT ON durable_worktree_view_state
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_worktree_view_state_payload_limit_update BEFORE UPDATE ON durable_worktree_view_state
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_repository_configuration_payload_limit_insert BEFORE INSERT ON durable_repository_configuration
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_repository_configuration_payload_limit_update BEFORE UPDATE ON durable_repository_configuration
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_tracker_connections_payload_limit_insert BEFORE INSERT ON durable_tracker_connections
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_tracker_connections_payload_limit_update BEFORE UPDATE ON durable_tracker_connections
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_tracker_bindings_payload_limit_insert BEFORE INSERT ON durable_tracker_bindings
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_tracker_bindings_payload_limit_update BEFORE UPDATE ON durable_tracker_bindings
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_authorized_repositories_payload_limit_insert BEFORE INSERT ON durable_authorized_repositories
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_authorized_repositories_payload_limit_update BEFORE UPDATE ON durable_authorized_repositories
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_remote_deployment_consent_payload_limit_insert BEFORE INSERT ON durable_remote_deployment_consent
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_remote_deployment_consent_payload_limit_update BEFORE UPDATE ON durable_remote_deployment_consent
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;
