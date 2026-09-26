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

CREATE TRIGGER durable_provider_profiles_payload_limit_insert BEFORE INSERT ON durable_provider_profiles
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_provider_profiles_payload_limit_update BEFORE UPDATE ON durable_provider_profiles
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

CREATE TRIGGER durable_account_registry_payload_limit_insert BEFORE INSERT ON durable_account_registry
WHEN length(CAST(NEW.payload AS BLOB)) > 262144
BEGIN
    SELECT RAISE(ABORT, 'durable payload exceeds 262144 bytes');
END;

CREATE TRIGGER durable_account_registry_payload_limit_update BEFORE UPDATE ON durable_account_registry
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
