use ngg::error::{IpcError, IpcErrorCode};
use ngg::repository_insights_commands::{
    admission_failure, unavailable_for_scope_refusal, validate_coupling_read,
};
use shared_types::{CiInsights, CiInsightsUnavailableReason};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::ReadResult;

#[test]
fn pr_insights_scope_refusal_is_an_authorization_error() {
    let refusal = IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });
    assert_eq!(
        admission_failure(refusal).expect_err("scope refusal must fail").code,
        IpcErrorCode::RepositoryNotInSession
    );
}

#[test]
fn pr_insights_session_loss_is_typed_unavailable() {
    for error in
        [shared_errors::Error::RemotePeerClosed, shared_errors::Error::RemoteSessionUnavailable]
    {
        let state = admission_failure(IpcError::from(error)).expect("PR insight state");
        assert_eq!(
            state,
            shared_types::RepositoryPrInsightsState::Unavailable {
                reason: shared_types::PrInsightsUnavailableReason::RemoteSession,
            }
        );
    }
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
            reason: shared_types::repository_insights::ActivityUnavailableReason::RemoteSession,
        }
    ));

    let closed = IpcError::from(shared_errors::Error::RemotePeerClosed);
    let hotspots = ngg::repository_insights_commands::unavailable_hotspots_read(Err(closed))
        .expect("closed remote hotspots");
    assert!(matches!(hotspots, FileHotspots::Unavailable { reason } if reason == "remoteSession"));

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
fn remote_protocol_mismatch_is_never_repository_unavailable() {
    const RESULT_MISMATCH: &str = "remote result mismatch";
    let mismatch =
        || IpcError::from(shared_errors::Error::RemoteTransport { reason: RESULT_MISMATCH });
    assert_eq!(
        ngg::repository_insights_commands::unavailable_activity_read(Err(mismatch()))
            .expect_err("activity mismatch must fail")
            .code,
        IpcErrorCode::Transport
    );
    assert_eq!(
        ngg::repository_insights_commands::unavailable_hotspots_read(Err(mismatch()))
            .expect_err("hotspots mismatch must fail")
            .code,
        IpcErrorCode::Transport
    );
    assert_eq!(
        validate_coupling_read(Err(mismatch()), &[]).expect_err("coupling mismatch must fail").code,
        IpcErrorCode::Transport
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
    let errors = [
        shared_errors::Error::RepositoryPathUnavailable { path: "missing".into() },
        shared_errors::Error::RepositoryNotFound { path: "missing".into() },
    ];
    assert_eq!(errors.len(), 2);
    for error in errors {
        let report = validate_coupling_read(Err(IpcError::from(error)), &selected)
            .expect("unavailable report");
        assert!(matches!(
            report,
            shared_types::repository_insights::CouplingReport::Unavailable {
                reason: shared_types::repository_insights::CouplingUnavailableReason::Repository
            }
        ));
    }
}

#[test]
fn closed_remote_coupling_read_is_typed_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let closed = Err(IpcError::from(shared_errors::Error::RemotePeerClosed));
    let report = validate_coupling_read(closed, &selected).expect("closed remote report");
    assert!(matches!(
        report,
        shared_types::repository_insights::CouplingReport::Unavailable {
            reason: shared_types::repository_insights::CouplingUnavailableReason::RemoteSession,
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
fn admitted_scope_refusal_for_an_existing_nonrepository_is_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let denied = Err(IpcError::from(shared_errors::Error::RepositoryNotInSession {
        path: Some(directory.path().to_path_buf()),
    }));

    let report = validate_coupling_read(denied, &selected).expect("unavailable report");
    assert!(matches!(
        report,
        shared_types::repository_insights::CouplingReport::Unavailable {
            reason: shared_types::repository_insights::CouplingUnavailableReason::Repository
        }
    ));
}

#[test]
fn denied_metadata_error_does_not_mark_repository_unavailable() {
    let denied = shared_errors::Error::Repo {
        operation: "repository_metadata",
        path: None,
        detail: "host I/O failure".to_owned(),
    };
    let refusal = IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None });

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

#[test]
fn ci_session_loss_returns_typed_unavailable() {
    for error in
        [shared_errors::Error::RemotePeerClosed, shared_errors::Error::RemoteSessionUnavailable]
    {
        let report = ngg::provider_commands::ci_insights_result(Err(error)).expect("CI report");
        assert_eq!(
            report,
            CiInsights::Unavailable { reason: CiInsightsUnavailableReason::RemoteSession }
        );
    }
}

#[test]
fn ci_refusals_and_protocol_errors_remain_failures() {
    let cases = [
        (
            shared_errors::Error::RepositoryNotInSession { path: None },
            IpcErrorCode::RepositoryNotInSession,
        ),
        (
            shared_errors::Error::RemoteTransport { reason: "result mismatch" },
            IpcErrorCode::Transport,
        ),
    ];
    assert_eq!(cases.len(), 2);
    for (error, code) in cases {
        assert_eq!(
            ngg::provider_commands::ci_insights_result(Err(error)).expect_err("CI error").code,
            code
        );
    }
}
