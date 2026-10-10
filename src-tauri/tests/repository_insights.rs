use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::history_purge::classify_history_size_read;
use ngg::repository_insights_commands::validate_coupling_read;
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
fn remote_repository_loss_is_typed_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let lost = Err(IpcError::repository_path_unavailable("remote repository is missing"));

    let report = validate_coupling_read(lost, &selected).expect("unavailable report");

    assert!(matches!(
        report,
        shared_types::repository_insights::CouplingReport::Unavailable {
            reason: shared_types::repository_insights::CouplingUnavailableReason::Repository
        }
    ));
}

#[test]
fn remote_coupling_error_keeps_its_typed_code() {
    let selected = vec!["src/a.ts".to_owned()];
    let denied = IpcError::from(&shared_errors::Error::ProviderRepositoryNotAdmitted {
        repository: "repo".to_owned(),
    });
    assert!(denied.source.is_none());
    let expected_code = denied.code;
    let expected_message = denied.message.clone();

    let error =
        validate_coupling_read(Err(denied), &selected).expect_err("remote denial must fail");

    assert_eq!(error.code, expected_code);
    assert_eq!(error.message, expected_message);
}

#[test]
fn vanished_repository_coupling_read_is_typed_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("vanished-repository");
    let vanished =
        Err(IpcError::from(shared_errors::Error::RepositoryPathUnavailable { path: missing }));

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
fn scope_refusal_is_not_reclassified_by_reopening_a_missing_path() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("missing");
    let refused =
        IpcError::from(shared_errors::Error::RepositoryNotInSession { path: Some(missing) });
    let error = validate_coupling_read(Err(refused), &["src/a.ts".to_owned()])
        .expect_err("admission refusal must remain typed");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn message_and_history_size_reads_preserve_session_scope_refusal() {
    let denied = || IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    let message = ngg::ipc::unavailable_message_insights(denied())
        .expect_err("message insight refusal must fail");
    assert_eq!(message.code, IpcErrorCode::RepositoryNotInSession);
    let size =
        classify_history_size_read(Err(denied())).expect_err("history size refusal must fail");
    assert_eq!(size.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn missing_repository_history_size_is_typed_unavailable() {
    let error = IpcError::repository_path_unavailable("repository missing");
    let report = classify_history_size_read(Err(error)).expect("missing repository outcome");
    assert!(matches!(
        report,
        shared_types::repository_insights::HistorySizeOutcome::Unavailable {
            reason: shared_types::repository_insights::HistorySizeUnavailable::Repository
        }
    ));
}

#[test]
fn malformed_coupling_read_remains_an_ipc_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let malformed = Ok(ReadResult::FileHotspots(FileHotspots::IndexBuilding));

    let error = validate_coupling_read(malformed, &selected).expect_err("malformed read must fail");

    assert_eq!(error.code, IpcErrorCode::Validation);
}
