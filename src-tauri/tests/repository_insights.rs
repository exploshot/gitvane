use ngg::error::{IpcError, IpcErrorCode};
use ngg::repository_insights_commands::{admission_failure, validate_coupling_read};
use tauri::Manager;
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::ReadResult;

#[tokio::test]
async fn remote_repository_pr_insights_reports_unavailable_session() {
    let directory = tempfile::tempdir().expect("directory");
    let sql = store::open_peer_sql_store(directory.path()).expect("SQL store");
    let instance = store::CacheInstance::cli().expect("cache instance");
    let (cache, _) = store::open_cache_store(directory.path(), &instance).expect("cache store");
    let app = tauri::test::mock_app();
    assert!(app.manage(std::sync::Arc::new(sql)));
    assert!(app.manage(std::sync::Arc::new(cache)));

    let state = ngg::repository_insights_commands::get_repository_pr_insights(
        "remote://review-host/worktree".to_owned(),
        app.state::<std::sync::Arc<store::SqlStore>>(),
        app.state::<std::sync::Arc<store::StoreHandle>>(),
    )
    .await
    .expect("remote session must be unavailable");

    assert!(matches!(
        state,
        shared_types::RepositoryPrInsightsState::Unavailable {
            reason: shared_types::PrInsightsUnavailableReason::RemoteSession,
        }
    ));
}

#[test]
fn pr_insights_scope_refusal_is_an_authorization_error() {
    let refusal = IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    assert_eq!(
        admission_failure(refusal).expect_err("scope refusal must fail").code,
        IpcErrorCode::RepositoryNotInSession
    );
}

#[test]
fn repository_insight_reads_report_missing_paths_without_hiding_denials() {
    let missing = IpcError::repository_path_unavailable("repository disappeared");
    let activity = ngg::repository_insights_commands::unavailable_activity_read(Err(missing))
        .expect("typed activity");
    assert!(matches!(
        activity,
        shared_types::repository_insights::RepositoryActivity::Unavailable {
            reason: shared_types::repository_insights::ActivityUnavailableReason::Repository
        }
    ));

    let missing = IpcError::from(shared_errors::Error::RepositoryNotFound {
        path: std::path::PathBuf::from("missing"),
    });
    let hotspots = ngg::repository_insights_commands::unavailable_hotspots_read(Err(missing))
        .expect("typed hotspots");
    assert!(matches!(hotspots, FileHotspots::Unavailable { .. }));

    let closed = IpcError::from(shared_errors::Error::RemotePeerClosed);
    let activity = ngg::repository_insights_commands::unavailable_activity_read(Err(closed))
        .expect("closed remote activity");
    assert!(matches!(
        activity,
        shared_types::repository_insights::RepositoryActivity::Unavailable {
            reason: shared_types::repository_insights::ActivityUnavailableReason::Repository,
        }
    ));

    let closed = IpcError::from(shared_errors::Error::RemotePeerClosed);
    let hotspots = ngg::repository_insights_commands::unavailable_hotspots_read(Err(closed))
        .expect("closed remote hotspots");
    assert!(matches!(hotspots, FileHotspots::Unavailable { .. }));

    let denied = IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    assert_eq!(
        ngg::repository_insights_commands::unavailable_activity_read(Err(denied))
            .expect_err("denied activity")
            .code,
        IpcErrorCode::RepositoryNotInSession
    );
    let denied = IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    assert_eq!(
        ngg::repository_insights_commands::unavailable_hotspots_read(Err(denied))
            .expect_err("denied hotspots")
            .code,
        IpcErrorCode::RepositoryNotInSession
    );
}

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
fn closed_remote_coupling_read_is_typed_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let closed = Err(IpcError::from(shared_errors::Error::RemotePeerClosed));
    let report = validate_coupling_read(closed, &selected).expect("closed remote report");
    assert!(matches!(
        report,
        shared_types::repository_insights::CouplingReport::Unavailable {
            reason: shared_types::repository_insights::CouplingUnavailableReason::Repository,
        }
    ));
}

#[test]
fn non_repository_coupling_read_is_typed_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let missing = Err(IpcError::from(shared_errors::Error::RepositoryNotFound {
        path: std::path::PathBuf::from("non-repository"),
    }));

    let report = validate_coupling_read(missing, &selected).expect("unavailable report");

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
fn vanished_path_scope_refusal_remains_an_authorization_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("vanished-repository");
    let vanished =
        Err(IpcError::from(shared_errors::Error::RepositoryNotInSession { path: Some(missing) }));

    let error = validate_coupling_read(vanished, &selected).expect_err("scope refusal must fail");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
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
fn malformed_coupling_read_remains_an_ipc_error() {
    let selected = vec!["src/a.ts".to_owned()];
    let malformed = Ok(ReadResult::FileHotspots(FileHotspots::IndexBuilding));

    let error = validate_coupling_read(malformed, &selected).expect_err("malformed read must fail");

    assert_eq!(error.code, IpcErrorCode::Validation);
}
