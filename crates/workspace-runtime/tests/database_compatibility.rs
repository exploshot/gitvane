use shared_errors::{Error, ErrorClass};
use shared_types::remote_protocol::ProtocolText;
use workspace_runtime::database_compatibility::daemon_database_error;

fn version(value: &str) -> ProtocolText {
    ProtocolText::try_from(value.to_owned()).expect("version")
}

#[test]
fn daemon_schema_refusal_names_both_binaries_and_drain_remedy() {
    let error = daemon_database_error(
        Error::PeerDatabaseNewer { version_found: 126, version_expected: 125 },
        &version("gv-new"),
        &version("daemon-old"),
    );
    assert!(matches!(&error, Error::DaemonDatabaseNewer {
        client_version, daemon_version, version_found: 126, version_expected: 125,
    } if client_version == "gv-new" && daemon_version == "daemon-old"));
    assert_eq!(error.code(), "peer_database_newer");
    assert_eq!(error.class(), ErrorClass::Refused);
    assert_eq!(shared_errors::error_class_for_code(error.code()), Some(ErrorClass::Refused));
    let message = error.to_string();
    assert!(message.contains("gv/client gv-new; daemon daemon-old"));
    assert!(message.contains("database schema 126; supported schema 125"));
    assert!(
        message
            .contains("Drain active work; deploy compatible gv + gitvane-daemon; restart daemon")
    );
    assert!(message.contains("Do not downgrade DB"));
}

#[test]
fn identical_package_versions_do_not_hide_incompatible_schema_identities() {
    let error = daemon_database_error(
        Error::PeerDatabaseNewer { version_found: 126, version_expected: 126 },
        &version("0.1.0"),
        &version("0.1.0"),
    );
    assert!(matches!(
        error,
        Error::DaemonDatabaseNewer { version_found: 126, version_expected: 126, .. }
    ));
}

#[test]
fn unrelated_failure_keeps_its_typed_cause() {
    let error = daemon_database_error(
        Error::StoreBusy { operation: "schema", table: "state".to_owned() },
        &version("gv-new"),
        &version("daemon-old"),
    );
    assert!(matches!(error, Error::StoreBusy { operation: "schema", .. }));
}

#[test]
fn maximum_version_and_schema_values_retain_the_remedy_on_the_wire() {
    let identity = version(&"v".repeat(shared_types::remote_protocol::MAX_DETAIL_CHARACTERS));
    let error = daemon_database_error(
        Error::PeerDatabaseNewer { version_found: u32::MAX, version_expected: u32::MAX - 1 },
        &identity,
        &identity,
    );
    let wire = ProtocolText::from_diagnostic(&error.to_string()).expect("wire message");
    assert!(wire.as_str().contains("database schema 4294967295; supported schema 4294967294"));
    assert!(
        wire.as_str()
            .contains("Drain active work; deploy compatible gv + gitvane-daemon; restart daemon")
    );
    assert!(wire.as_str().ends_with("Do not downgrade DB."));
    assert!(wire.as_str().contains('…'));
}
