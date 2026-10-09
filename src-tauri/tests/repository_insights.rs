use gitvane_core::error::{IpcError, IpcErrorCode};
use gitvane_core::repository_insights_commands::validate_coupling_read;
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
fn malformed_coupling_read_remains_an_ipc_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let malformed = Ok(ReadResult::FileHotspots(FileHotspots::IndexBuilding));

    let error = validate_coupling_read(malformed, &selected).expect_err("malformed read must fail");

    assert_eq!(error.code, IpcErrorCode::Validation);
}
