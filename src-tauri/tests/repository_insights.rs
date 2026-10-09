use ngg::error::{IpcError, IpcErrorCode};
use ngg::repository_insights_commands::{unavailable_for_scope_refusal, validate_coupling_read};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::ReadResult;

#[test]
fn denied_coupling_read_remains_an_ipc_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let denied = Err(IpcError::from(shared_errors::Error::ProviderRepositoryNotAdmitted {
        repository: "repo".to_owned(),
    }));

    let error = validate_coupling_read(denied, &selected).expect_err("denied read must fail");

    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn vanished_repository_coupling_read_is_typed_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("vanished-repository");
    let vanished =
        Err(IpcError::from(shared_errors::Error::RepositoryNotInSession { path: Some(missing) }));

    let report = validate_coupling_read(vanished, &selected).expect("unavailable report");

    assert!(matches!(
        report,
        shared_types::repository_insights::CouplingReport::Unavailable {
            reason: shared_types::repository_insights::CouplingUnavailableReason::Repository
        }
    ));
}

#[test]
fn admitted_scope_refusal_for_an_existing_path_remains_an_ipc_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let denied = Err(IpcError::from(shared_errors::Error::RepositoryNotInSession {
        path: Some(directory.path().to_path_buf()),
    }));

    let error = validate_coupling_read(denied, &selected).expect_err("denied read must fail");

    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn denied_metadata_error_does_not_mark_repository_unavailable() {
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let refusal = shared_errors::Error::RepositoryNotInSession { path: None };

    let error = unavailable_for_scope_refusal(refusal, Err(denied))
        .expect_err("permission errors must preserve the scope refusal");

    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn malformed_coupling_read_remains_an_ipc_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let malformed = Ok(ReadResult::FileHotspots(FileHotspots::IndexBuilding));

    let error = validate_coupling_read(malformed, &selected).expect_err("malformed read must fail");

    assert_eq!(error.code, IpcErrorCode::Validation);
}
