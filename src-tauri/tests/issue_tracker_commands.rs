use ngg::error::IpcErrorCode;
use ngg::issue_tracker_commands::{
    TrackerConnectOutcome, TrackerCredentialState, persist_connected_tracker,
};
use shared_errors::Error;
use shared_types::TrackerConnection;

const ISSUE_TRACKER_COMMANDS_SOURCE: &str = include_str!("../src/issue_tracker_commands.rs");

fn connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: "work".into(),
        base_url: "https://tracker.example/".into(),
        label: "Work".into(),
    }
}

#[test]
fn admitted_issue_tracker_reads_use_the_canonical_worktree_path() {
    assert!(
        ISSUE_TRACKER_COMMANDS_SOURCE
            .contains("run_repository_workdir_operation(repo_path, GitOperationKind::Read")
    );
    assert!(ISSUE_TRACKER_COMMANDS_SOURCE.contains("get_bindings_impl(&store, &canonical)"));
}

fn storage_failure() -> Error {
    Error::Store {
        operation: "put",
        table: "tracker_connections_v1".into(),
        detail: "disk full".into(),
    }
}

#[test]
fn new_connection_reports_both_persistence_and_cleanup_failure_with_recovery_identity() {
    let result = persist_connected_tracker(
        connection(),
        false,
        || Err(storage_failure()),
        || {
            Err(Error::Provider {
                provider: "YouTrack".into(),
                detail: "keychain unavailable".into(),
            })
        },
    )
    .unwrap();
    let TrackerConnectOutcome::Partial { connection, credentials, metadata_error, cleanup_error } =
        result
    else {
        panic!("partial setup expected")
    };
    assert_eq!(connection.connection_id, "work");
    assert_eq!(connection.base_url, "https://tracker.example/");
    assert!(matches!(credentials, TrackerCredentialState::CleanupUncertain));
    assert_eq!(metadata_error.code, IpcErrorCode::Store);
    assert!(metadata_error.message.contains("disk full"));
    let cleanup = cleanup_error.unwrap();
    assert_eq!(cleanup.code, IpcErrorCode::Provider);
    assert!(cleanup.message.contains("keychain unavailable"));
}

#[test]
fn existing_connection_reports_changed_credentials_without_removing_them() {
    let result = persist_connected_tracker(
        connection(),
        true,
        || Err(storage_failure()),
        || panic!("existing credentials must not be deleted"),
    )
    .unwrap();
    let TrackerConnectOutcome::Partial { credentials, metadata_error, cleanup_error, .. } = result
    else {
        panic!("partial update expected")
    };
    assert!(matches!(credentials, TrackerCredentialState::Saved));
    assert_eq!(metadata_error.code, IpcErrorCode::Store);
    assert!(cleanup_error.is_none());
}

#[test]
fn successful_rollback_returns_the_original_storage_error() {
    let error =
        persist_connected_tracker(connection(), false, || Err(storage_failure()), || Ok(()))
            .unwrap_err();
    assert_eq!(error.code, IpcErrorCode::Store);
    assert!(error.message.contains("disk full"));
}

#[test]
fn successful_persistence_does_not_remove_credentials() {
    let result = persist_connected_tracker(
        connection(),
        false,
        || Ok(()),
        || panic!("successful credentials must remain"),
    )
    .unwrap();
    assert!(
        matches!(result, TrackerConnectOutcome::Connected { connection: saved } if saved == connection())
    );
}

#[test]
fn partial_setup_serializes_the_recovery_fields_used_by_the_frontend() {
    let outcome =
        persist_connected_tracker(connection(), true, || Err(storage_failure()), || Ok(()))
            .unwrap();
    let wire = serde_json::to_value(outcome).unwrap();
    assert_eq!(wire["kind"], "partial");
    assert_eq!(wire["credentials"], "saved");
    assert_eq!(wire["connection"]["connectionId"], "work");
    assert_eq!(wire["metadataError"]["code"], "store");
    assert!(wire["cleanupError"].is_null());
    assert!(wire.get("metadata_error").is_none());
    assert!(wire.get("cleanup_error").is_none());
}
