use ngg::agent_run_commands::classify_agent_run_stats;
use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::history_purge::classify_history_size_read;
use ngg::ipc::{
    classify_file_hotspots_read, classify_graph_date_map_read, classify_graph_date_selection_read,
    classify_graph_heat_read, unavailable_message_insights,
};
use ngg::repository_insights_commands::{
    admission_failure, coupling_selection_unavailable, validate_coupling_read,
};
use shared_types::repository_insights::{
    CouplingReport, CouplingUnavailableReason, GraphDateMapOutcome, GraphDateSelectionOutcome,
    GraphHeatRangeOutcome, GraphInsightUnavailableReason, HistorySizeOutcome,
    HistorySizeUnavailable, RepositoryAgentRunStatsOutcome,
};
use shared_types::{CiInsights, CiInsightsUnavailableReason};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::ReadResult;

#[test]
fn oversized_coupling_selection_is_typed_unavailable() {
    let limit = workspace_runtime::repository_insights::COUPLING_SELECTION_LIMIT;
    let paths: Vec<String> = (0..=limit).map(|index| format!("src/file-{index}.ts")).collect();
    assert_eq!(paths.len(), limit + 1);
    assert!(coupling_selection_unavailable(&paths[..limit]).expect("bounded selection").is_none());
    assert_eq!(
        coupling_selection_unavailable(&paths).expect("large selection"),
        Some(CouplingReport::Unavailable {
            reason: CouplingUnavailableReason::SelectionLimit { selected: paths.len(), limit },
        })
    );
    let mut invalid_paths = paths;
    invalid_paths[0] = "../outside.ts".to_owned();
    assert_eq!(
        coupling_selection_unavailable(&invalid_paths)
            .expect_err("invalid path in large selection")
            .code,
        IpcErrorCode::Validation
    );
}

async fn non_repository_read(path: &str) -> IpcError {
    ngg::ipc::dispatch::run_repository_read(
        None,
        path.to_owned(),
        workspace_runtime::reads::ReadOperation::Status {},
        workspace_runtime::reads::ReadServices::default(),
        None,
    )
    .await
    .expect_err("non repository read must be unavailable")
}

#[tokio::test]
async fn existing_ungranted_non_repository_is_refused_through_ipc_scope() {
    let directory = tempfile::tempdir().expect("non repository directory");
    let path = directory.path().to_str().expect("UTF-8 path");
    let error = non_repository_read(path).await;
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    let operation = ngg::ipc::dispatch::run_repository_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        || Ok(()),
    )
    .await
    .expect_err("non repository operation must be unavailable");
    assert_eq!(operation.code, IpcErrorCode::RepositoryNotInSession);
    let stack = ngg::ipc::dispatch::run_repository_identity_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        |identity_path| -> shared_errors::Result<std::path::PathBuf> { Ok(identity_path) },
    )
    .await
    .expect_err("stack identity must be unavailable");
    assert_eq!(stack.code, IpcErrorCode::RepositoryNotInSession);
    let draft = ngg::ipc::dispatch::run_repository_workdir_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        |_| Ok(()),
    )
    .await
    .expect_err("review draft repository must be unavailable");
    assert_eq!(draft.code, IpcErrorCode::RepositoryNotInSession);
    let history = ngg::ipc::dispatch::run_repository_read_in_lane(
        None,
        path.to_owned(),
        workspace_runtime::reads::ReadOperation::Status {},
        workspace_runtime::reads::ReadServices::default(),
        None,
        workspace_runtime::jobs::JobLane::Background,
    )
    .await
    .expect_err("history repository must be unavailable");
    assert_eq!(history.code, IpcErrorCode::RepositoryNotInSession);

    let refused = validate_coupling_read(Err(error), &[]).expect_err("grant refusal");
    assert_eq!(refused.code, IpcErrorCode::RepositoryNotInSession);
    let unavailable = || {
        IpcError::from(shared_errors::Error::RepositoryPathUnavailable {
            path: directory.path().to_path_buf(),
        })
    };
    let coupling = validate_coupling_read(Err(unavailable()), &[]).expect("coupling unavailable");
    assert!(matches!(
        coupling,
        CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository }
    ));
    let history = classify_history_size_read(Err(unavailable())).expect("history unavailable");
    assert!(matches!(
        history,
        HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Repository }
    ));
    let hotspots = classify_file_hotspots_read(Err(unavailable())).expect("hotspots unavailable");
    assert!(matches!(hotspots, FileHotspots::Unavailable { .. }));
    let date_map = classify_graph_date_map_read(Err(unavailable())).expect("date map unavailable");
    assert!(matches!(
        date_map,
        GraphDateMapOutcome::Unavailable { reason: GraphInsightUnavailableReason::Repository }
    ));
    let selection =
        classify_graph_date_selection_read(Err(unavailable())).expect("date selection unavailable");
    assert!(matches!(
        selection,
        GraphDateSelectionOutcome::Unavailable {
            reason: GraphInsightUnavailableReason::Repository
        }
    ));
    let heat = classify_graph_heat_read(Err(unavailable())).expect("heat unavailable");
    assert!(matches!(
        heat,
        GraphHeatRangeOutcome::Unavailable { reason: GraphInsightUnavailableReason::Repository }
    ));
    let message = unavailable_message_insights(unavailable()).expect("message unavailable");
    assert_eq!(message.availability, shared_types::MessageAvailability::Unavailable);
    let stats = classify_agent_run_stats(Err(unavailable())).expect("agent stats unavailable");
    assert_eq!(stats, RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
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
fn vanished_path_is_typed_repository_unavailable() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("vanished-repository");
    let vanished =
        Err(IpcError::from(shared_errors::Error::RepositoryPathUnavailable { path: missing }));

    let outcome = validate_coupling_read(vanished, &selected).expect("repository loss outcome");
    assert!(matches!(
        outcome,
        CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository }
    ));
}

#[test]
fn admitted_scope_refusal_for_an_existing_nonrepository_remains_refused() {
    let selected = vec!["src/a.ts".to_owned()];
    let directory = tempfile::tempdir().expect("directory");
    let denied = Err(IpcError::from(shared_errors::Error::RepositoryNotInSession {
        path: Some(directory.path().to_path_buf()),
    }));

    let error = validate_coupling_read(denied, &selected).expect_err("scope refusal");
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

fn insight_error(code: IpcErrorCode) -> IpcError {
    let mut error = IpcError::not_found("insight source unavailable");
    error.code = code;
    error
}

#[test]
fn every_insight_classifies_repository_and_remote_loss() {
    let cases = [
        (IpcErrorCode::RepositoryPathUnavailable, false),
        (IpcErrorCode::RepositoryNotFound, false),
        (IpcErrorCode::RemotePeerClosed, true),
    ];
    assert_eq!(cases.len(), 3);
    for (code, remote) in cases {
        let coupling = validate_coupling_read(Err(insight_error(code)), &["src/a.ts".to_owned()])
            .expect("coupling unavailable");
        assert!(matches!(coupling, CouplingReport::Unavailable { reason }
            if reason == if remote { CouplingUnavailableReason::RemoteSession } else { CouplingUnavailableReason::Repository }));
        let hotspots =
            classify_file_hotspots_read(Err(insight_error(code))).expect("hotspots unavailable");
        assert!(matches!(hotspots, FileHotspots::Unavailable { .. }));
        let map =
            classify_graph_date_map_read(Err(insight_error(code))).expect("date map unavailable");
        assert!(matches!(map, GraphDateMapOutcome::Unavailable { reason }
            if reason == if remote { GraphInsightUnavailableReason::RemoteSession } else { GraphInsightUnavailableReason::Repository }));
        let selection = classify_graph_date_selection_read(Err(insight_error(code)))
            .expect("date selection unavailable");
        assert!(matches!(selection, GraphDateSelectionOutcome::Unavailable { reason }
            if reason == if remote { GraphInsightUnavailableReason::RemoteSession } else { GraphInsightUnavailableReason::Repository }));
        let heat = classify_graph_heat_read(Err(insight_error(code))).expect("heat unavailable");
        assert!(matches!(heat, GraphHeatRangeOutcome::Unavailable { reason }
            if reason == if remote { GraphInsightUnavailableReason::RemoteSession } else { GraphInsightUnavailableReason::Repository }));
        let size = classify_history_size_read(Err(insight_error(code))).expect("size unavailable");
        assert!(matches!(size, HistorySizeOutcome::Unavailable { reason }
            if reason == if remote { HistorySizeUnavailable::RemoteSession } else { HistorySizeUnavailable::Repository }));
        let message =
            unavailable_message_insights(insight_error(code)).expect("message unavailable");
        assert_eq!(message.availability, shared_types::MessageAvailability::Unavailable);
        let stats =
            classify_agent_run_stats(Err(insight_error(code))).expect("agent stats unavailable");
        assert_eq!(stats, RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
    }
}

#[test]
fn worktree_loss_retains_its_distinct_message_reason_and_does_not_become_repository_loss() {
    let code = IpcErrorCode::WorktreeNotAWorkingTree;
    let selected = &["src/a.ts".to_owned()];
    assert_eq!(validate_coupling_read(Err(insight_error(code)), selected).unwrap_err().code, code);
    assert_eq!(classify_file_hotspots_read(Err(insight_error(code))).unwrap_err().code, code);
    assert_eq!(classify_graph_date_map_read(Err(insight_error(code))).unwrap_err().code, code);
    assert_eq!(
        classify_graph_date_selection_read(Err(insight_error(code))).unwrap_err().code,
        code
    );
    assert_eq!(classify_graph_heat_read(Err(insight_error(code))).unwrap_err().code, code);
    assert_eq!(classify_history_size_read(Err(insight_error(code))).unwrap_err().code, code);
    assert_eq!(classify_agent_run_stats(Err(insight_error(code))).unwrap_err().code, code);
    let message = unavailable_message_insights(insight_error(code)).expect("worktree unavailable");
    assert_eq!(message.availability, shared_types::MessageAvailability::Unavailable);
    assert!(matches!(
        message.unavailable_reason,
        Some(shared_types::MessageUnavailableReason::Worktree)
    ));
}

#[test]
fn every_insight_preserves_transport_and_protocol_errors() {
    let codes = [
        IpcErrorCode::Transport,
        IpcErrorCode::RemoteConnect,
        IpcErrorCode::RemoteProtocol,
        IpcErrorCode::RemoteDaemonArtifactUnavailable,
        IpcErrorCode::RemoteRequestCapacityBusy,
    ];
    assert_eq!(codes.len(), 5);
    for code in codes {
        let selected = &["src/a.ts".to_owned()];
        assert_eq!(
            validate_coupling_read(Err(insight_error(code)), selected)
                .expect_err("coupling error")
                .code,
            code
        );
        assert_eq!(
            classify_file_hotspots_read(Err(insight_error(code))).expect_err("hotspot error").code,
            code
        );
        assert_eq!(
            classify_graph_date_map_read(Err(insight_error(code)))
                .expect_err("date map error")
                .code,
            code
        );
        assert_eq!(
            classify_graph_date_selection_read(Err(insight_error(code)))
                .expect_err("date selection error")
                .code,
            code
        );
        assert_eq!(
            classify_graph_heat_read(Err(insight_error(code))).expect_err("heat error").code,
            code
        );
        assert_eq!(
            classify_history_size_read(Err(insight_error(code))).expect_err("size error").code,
            code
        );
        assert_eq!(
            unavailable_message_insights(insight_error(code)).expect_err("message error").code,
            code
        );
        assert_eq!(
            classify_agent_run_stats(Err(insight_error(code))).expect_err("stats error").code,
            code
        );
    }
}

#[test]
fn every_insight_preserves_scope_and_grant_refusal() {
    let codes = [IpcErrorCode::RepositoryNotInSession, IpcErrorCode::Validation];
    assert_eq!(codes.len(), 2);
    for code in codes {
        let selected = &["src/a.ts".to_owned()];
        assert_eq!(
            validate_coupling_read(Err(insight_error(code)), selected)
                .expect_err("coupling refusal")
                .code,
            code
        );
        assert_eq!(
            classify_file_hotspots_read(Err(insight_error(code)))
                .expect_err("hotspot refusal")
                .code,
            code
        );
        assert_eq!(
            classify_graph_date_map_read(Err(insight_error(code)))
                .expect_err("date map refusal")
                .code,
            code
        );
        assert_eq!(
            classify_graph_date_selection_read(Err(insight_error(code)))
                .expect_err("date selection refusal")
                .code,
            code
        );
        assert_eq!(
            classify_graph_heat_read(Err(insight_error(code))).expect_err("heat refusal").code,
            code
        );
        assert_eq!(
            classify_history_size_read(Err(insight_error(code))).expect_err("size refusal").code,
            code
        );
        assert_eq!(
            unavailable_message_insights(insight_error(code)).expect_err("message refusal").code,
            code
        );
        assert_eq!(
            classify_agent_run_stats(Err(insight_error(code))).expect_err("stats refusal").code,
            code
        );
    }
}

#[test]
fn wrapped_remote_refusal_is_not_classified_as_session_loss() {
    let refused = || {
        IpcError::from(shared_errors::Error::RemoteCall {
            code: "repository_not_in_session",
            class: shared_errors::ErrorClass::Refused,
            message: "scope refused".to_owned(),
        })
    };
    let refused_code = refused().code;
    assert_eq!(refused_code, IpcErrorCode::RemoteProtocol);
    assert_eq!(
        validate_coupling_read(Err(refused()), &["src/a.ts".to_owned()])
            .expect_err("coupling refusal")
            .code,
        refused_code
    );
    assert_eq!(
        classify_file_hotspots_read(Err(refused())).expect_err("hotspot refusal").code,
        refused_code
    );
    assert_eq!(
        classify_graph_date_map_read(Err(refused())).expect_err("date map refusal").code,
        refused_code
    );
    assert_eq!(
        classify_graph_date_selection_read(Err(refused()))
            .expect_err("date selection refusal")
            .code,
        refused_code
    );
    assert_eq!(
        classify_graph_heat_read(Err(refused())).expect_err("heat refusal").code,
        refused_code
    );
    assert_eq!(
        classify_history_size_read(Err(refused())).expect_err("size refusal").code,
        refused_code
    );
    assert_eq!(
        unavailable_message_insights(refused()).expect_err("message refusal").code,
        refused_code
    );
    assert_eq!(
        classify_agent_run_stats(Err(refused())).expect_err("stats refusal").code,
        refused_code
    );
}
