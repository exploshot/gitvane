use ngg::agent_run_commands::classify_agent_run_stats;
use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::history_purge::classify_history_size_read;
use ngg::ipc::{
    classify_file_hotspots_read, classify_graph_date_map_read, classify_graph_date_selection_read,
    classify_graph_heat_read, unavailable_message_insights,
};
use ngg::repository_insights_commands::validate_coupling_read;
use shared_types::repository_insights::{
    CouplingReport, CouplingUnavailableReason, GraphDateMapOutcome, GraphDateSelectionOutcome,
    GraphHeatRangeOutcome, GraphInsightUnavailableReason, HistorySizeOutcome,
    HistorySizeUnavailable, RepositoryAgentRunStatsOutcome,
};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::reads::ReadResult;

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
async fn existing_non_repository_is_typed_unavailable_through_ipc_scope() {
    let directory = tempfile::tempdir().expect("non repository directory");
    let path = directory.path().to_str().expect("UTF-8 path");
    let error = non_repository_read(path).await;
    assert_eq!(error.code, IpcErrorCode::RepositoryNotFound);
    let operation = ngg::ipc::dispatch::run_repository_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        || Ok(()),
    )
    .await
    .expect_err("non repository operation must be unavailable");
    assert_eq!(operation.code, IpcErrorCode::RepositoryNotFound);
    let stack = ngg::ipc::dispatch::run_repository_identity_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        |identity_path| -> shared_errors::Result<std::path::PathBuf> { Ok(identity_path) },
    )
    .await
    .expect_err("stack identity must be unavailable");
    assert_eq!(stack.code, IpcErrorCode::RepositoryNotFound);
    let draft = ngg::ipc::dispatch::run_repository_workdir_operation(
        path.to_owned(),
        ngg::ipc::dispatch::GitOperationKind::Read,
        |_| Ok(()),
    )
    .await
    .expect_err("review draft repository must be unavailable");
    assert_eq!(draft.code, IpcErrorCode::RepositoryNotFound);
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
    assert_eq!(history.code, IpcErrorCode::RepositoryNotFound);

    let coupling = validate_coupling_read(Err(error), &[]).expect("coupling unavailable");
    assert!(matches!(
        coupling,
        CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository }
    ));
    let history = classify_history_size_read(Err(non_repository_read(path).await))
        .expect("history unavailable");
    assert!(matches!(
        history,
        HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Repository }
    ));
    let hotspots = classify_file_hotspots_read(Err(non_repository_read(path).await))
        .expect("hotspots unavailable");
    assert!(matches!(hotspots, FileHotspots::Unavailable { .. }));
    let date_map = classify_graph_date_map_read(Err(non_repository_read(path).await))
        .expect("date map unavailable");
    assert!(matches!(
        date_map,
        GraphDateMapOutcome::Unavailable { reason: GraphInsightUnavailableReason::Repository }
    ));
    let selection = classify_graph_date_selection_read(Err(non_repository_read(path).await))
        .expect("date selection unavailable");
    assert!(matches!(
        selection,
        GraphDateSelectionOutcome::Unavailable {
            reason: GraphInsightUnavailableReason::Repository
        }
    ));
    let heat =
        classify_graph_heat_read(Err(non_repository_read(path).await)).expect("heat unavailable");
    assert!(matches!(
        heat,
        GraphHeatRangeOutcome::Unavailable { reason: GraphInsightUnavailableReason::Repository }
    ));
    let message =
        unavailable_message_insights(non_repository_read(path).await).expect("message unavailable");
    assert_eq!(message.availability, shared_types::MessageAvailability::Unavailable);
    let stats = classify_agent_run_stats(Err(non_repository_read(path).await))
        .expect("agent stats unavailable");
    assert_eq!(stats, RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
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
        (IpcErrorCode::WorktreeNotAWorkingTree, false),
        (IpcErrorCode::RemotePeerClosed, true),
    ];
    assert_eq!(cases.len(), 4);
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
