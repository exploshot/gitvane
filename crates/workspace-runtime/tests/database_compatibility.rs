use shared_errors::Error;
use shared_types::remote_protocol::ProtocolText;
use workspace_runtime::database_compatibility::daemon_database_error;

fn version(value: &str) -> ProtocolText {
    ProtocolText::try_from(value.to_owned()).expect("version")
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
