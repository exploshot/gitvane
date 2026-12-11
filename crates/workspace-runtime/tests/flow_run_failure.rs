use shared_errors::{AgentRunError, Error, FlowRejection};
use shared_types::ipc_refusal::{IpcAgentRunRefusal, IpcRefusal, refusal};
use shared_types::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunFailure, RunGroupId,
    RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition,
};
use workspace_runtime::flow_live::{
    failed_run_error, idle_without_result, persisted_failed_run_error, plan_review_error,
};

const RUN_HEX: &str = "0123456789abcdef0123456789abcdef";
const IDLE_WITHOUT_RESULT: &str = "idleWithoutResult";

#[test]
fn idle_author_without_result_has_a_typed_refusal_and_keeps_its_run_identity() {
    let run_id = AgentRunId::try_from(RUN_HEX.to_owned()).expect("run id");
    let error = idle_without_result(run_id);
    assert_eq!(error.code(), "agent_run_failed");
    let Error::AgentRun { reason } = &error else {
        panic!("expected an agent run error, got {error:?}");
    };
    assert_eq!(
        reason,
        &AgentRunError::RunFailed {
            run_id: RUN_HEX.to_owned(),
            failure: IDLE_WITHOUT_RESULT.to_owned(),
        }
    );
    let typed_refusal = shared_types::ipc_refusal::refusal(&error);
    assert_eq!(
        typed_refusal,
        Some(IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::RunFailed,
            micro_vm_refusal: None,
        })
    );
    assert!(typed_refusal.is_some_and(|refusal| refusal.matches_code(error.code())));
    assert!(error.to_string().contains(RUN_HEX));
    assert!(error.to_string().contains(IDLE_WITHOUT_RESULT));
}

fn failed_run(failure: Option<RunFailure>) -> AgentRun {
    AgentRun {
        run_id: AgentRunId::try_from(RUN_HEX.to_owned()).expect("run id"),
        run_group_id: RunGroupId::new("group-1".to_owned()).expect("run group"),
        repository_id: "directory:1:2".to_owned(),
        display_name: None,
        provider: None,
        ticket_ref: None,
        worktree_id: None,
        worktree_path: None,
        kind: RunKind::LocalTask,
        state: RunState::Failed,
        required_isolation: IsolationClass::MicroVm,
        actual_isolation: Some(IsolationClass::MicroVm),
        attempt: RunAttempt::new(1),
        revision: 5,
        disposition: WorktreeDisposition::None,
        failure,
        waiting_reset_at_ms: None,
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_100,
    }
}

#[test]
fn flow_names_the_failed_run_cause() {
    let cases = [
        (RunFailure::RunnerExitCode { code: 1 }, "runnerExitCode: 1"),
        (RunFailure::RunnerLost, "runnerLost"),
        (RunFailure::EgressSocketStalled, "egressSocketStalled"),
        (
            RunFailure::StagedBundleMismatch {
                path: "bundle".to_owned(),
                expected_sha256: "a".repeat(64),
                actual_sha256: "b".repeat(64),
                expected_bytes: 1,
                actual_bytes: 2,
            },
            "stagedBundleMismatch: {\"actualBytes\":2,\"actualSha256\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"expectedBytes\":1,\"expectedSha256\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"path\":\"bundle\"}",
        ),
    ];
    let mut observed = 0;
    for (failure, expected) in cases {
        let error = failed_run_error(&failed_run(Some(failure))).expect("typed run failure");
        assert_eq!(error.code(), "agent_run_failed");
        let Error::AgentRun { reason } = &error else {
            panic!("expected an agent run error, got {error:?}");
        };
        assert_eq!(
            reason,
            &AgentRunError::RunFailed { run_id: RUN_HEX.to_owned(), failure: expected.to_owned() }
        );
        assert!(error.to_string().contains(expected));
        observed += 1;
    }
    assert!(observed > 0);
    let no_output =
        Error::AgentRun { reason: AgentRunError::NoOutput { run_id: RUN_HEX.to_owned() } };
    let plan_error =
        plan_review_error(&failed_run(Some(RunFailure::RunnerExitCode { code: 1 })), no_output)
            .expect("plan failure lookup");
    let Error::AgentRun { reason } = plan_error else {
        panic!("expected an agent run error");
    };
    assert_eq!(
        reason,
        AgentRunError::RunFailed {
            run_id: RUN_HEX.to_owned(),
            failure: "runnerExitCode: 1".to_owned(),
        }
    );
}

#[test]
fn failed_run_without_a_recorded_failure_stays_unavailable() {
    let error = failed_run_error(&failed_run(None)).expect_err("no recorded failure");
    assert!(matches!(error, Error::Flow { reason: FlowRejection::ExecutionUnavailable }));
}

async fn persist_failure(
    store: &store::SqlStore,
    state: RunState,
    failure: RunFailure,
) -> AgentRun {
    let mut run = failed_run(None);
    run.state = RunState::Queued;
    run.actual_isolation = None;
    run.attempt = RunAttempt::new(0);
    run.revision = 0;
    let mut record = store::AgentRunRecord {
        run,
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: "flow-failure".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    };
    store.insert_agent_run(record.clone()).await.expect("queued run");
    record.run.state = state;
    record.run.failure = Some(failure.clone());
    record.run.revision += 1;
    record.run.updated_at_ms += 1;
    let step = AgentRunStep {
        run_id: record.run.run_id,
        sequence: 2,
        event_sequence: 0,
        attempt: record.run.attempt,
        revision: record.run.revision,
        run_state: state,
        kind: RunStepKind::Reconcile,
        state: RunStepState::Failed,
        started_at_ms: record.run.updated_at_ms,
        finished_at_ms: Some(record.run.updated_at_ms),
        failure: Some(failure),
    };
    store.transition_agent_run(record.run.run_id, 0, record, step).await.expect("failed run")
}

async fn write_tail(
    store: &store::SqlStore,
    root: &std::path::Path,
    run: &AgentRun,
    text: String,
) -> shared_types::agent_history::AgentArtifact {
    store
        .write_agent_artifact(
            root,
            run.run_id,
            Some(2),
            format!("guest-serial-tail-{}", run.attempt.value()),
            text.into_bytes(),
            run.updated_at_ms,
        )
        .await
        .expect("retained guest serial tail")
}

#[tokio::test]
async fn flow_refusal_preserves_legacy_runner_loss_step_and_retained_guest_tail() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run = persist_failure(&store, RunState::RecoveryBlocked, RunFailure::RunnerLost).await;
    write_tail(
        &store,
        directory.path(),
        &run,
        "gitvane-egress: refused route=chatgpt-model error=ClientDisconnected".to_owned(),
    )
    .await;
    let detail = store
        .get_agent_run_detail(run.run_id, None, None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("failure population");
    assert_eq!(detail.steps.len(), 2);
    assert_eq!(detail.artifacts.len(), 1);
    let error = persisted_failed_run_error(&store, Some(directory.path()), &run)
        .await
        .expect("flow failure");
    assert!(matches!(error, Error::AgentRun { reason: AgentRunError::RunFailed { .. } }));
    assert_eq!(error.code(), "agent_run_failed");
    assert_eq!(
        refusal(&error),
        Some(IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::RunFailed,
            micro_vm_refusal: None,
        })
    );
    let message = error.to_string();
    assert!(message.contains("runnerLost; failedStep=reconcile"));
    assert!(message.contains(
        "Guest tail: gitvane-egress: refused route=chatgpt-model error=ClientDisconnected"
    ));
}

#[tokio::test]
async fn flow_refusal_preserves_typed_stage_and_bounds_redacted_guest_tail() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run = persist_failure(
        &store,
        RunState::Failed,
        RunFailure::RunnerStageFailed { stage: shared_errors::MicroVmStage::Stream },
    )
    .await;
    let text = format!(
        "{}\nAuthorization: Bearer secret-value\nlast guest failure\napi_key=another-secret\nfatal \\x74oken=opaque123\n\u{1b}[31mguest stopped",
        "旧".repeat(4096)
    );
    write_tail(&store, directory.path(), &run, text).await;
    let error = persisted_failed_run_error(&store, Some(directory.path()), &run)
        .await
        .expect("flow failure");
    let message = error.to_string();
    assert!(message.contains("runnerStageFailed"));
    assert!(message.contains("\"stage\":\"stream\""));
    assert!(message.contains("last guest failure"));
    assert!(!message.contains("secret-value"));
    assert!(!message.contains("another-secret"));
    assert!(!message.contains("opaque123"));
    assert!(!message.contains('\u{1b}'));
    let tail = message.split_once("Guest tail: ").expect("retained tail").1;
    assert!(!tail.is_empty());
    assert!(tail.len() <= 4096);
    let mut record = store.get_agent_run(run.run_id).await.expect("failed run record");
    record.run.revision += 1;
    record.run.updated_at_ms += 1;
    let cleanup = AgentRunStep {
        run_id: run.run_id,
        sequence: record.run.revision + 1,
        event_sequence: 0,
        attempt: run.attempt,
        revision: record.run.revision,
        run_state: RunState::Failed,
        kind: RunStepKind::WorktreeCleanup,
        state: RunStepState::Failed,
        started_at_ms: record.run.updated_at_ms,
        finished_at_ms: Some(record.run.updated_at_ms),
        failure: run.failure.clone(),
    };
    let cleaned = store
        .transition_agent_run(run.run_id, run.revision, record, cleanup)
        .await
        .expect("cleanup after failure");
    let detail = store
        .get_agent_run_detail(run.run_id, None, None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("failure and cleanup population");
    assert_eq!(detail.steps.len(), 3);
    assert_eq!(detail.steps.last().expect("cleanup step").kind, RunStepKind::WorktreeCleanup);
    let error = persisted_failed_run_error(&store, Some(directory.path()), &cleaned)
        .await
        .expect("originating failure survives cleanup");
    assert_eq!(error.to_string(), message);
}

#[cfg(unix)]
#[tokio::test]
async fn flow_refusal_rejects_symlinked_retained_guest_tail() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run = persist_failure(&store, RunState::Failed, RunFailure::RunnerLost).await;
    let text = "retained guest failure".to_owned();
    let artifact = write_tail(&store, directory.path(), &run, text.clone()).await;
    let path = directory.path().join("agent-artifacts").join(&artifact.id);
    let target = directory.path().join("external-tail");
    std::fs::write(&target, text).expect("symlink target");
    std::fs::remove_file(&path).expect("replace artifact");
    std::os::unix::fs::symlink(&target, &path).expect("symlink artifact");
    let error = persisted_failed_run_error(&store, Some(directory.path()), &run)
        .await
        .expect_err("symlink refused");
    assert!(matches!(error, Error::AgentHistory { .. }));
    assert_eq!(
        std::fs::read_to_string(target).expect("unmodified target"),
        "retained guest failure"
    );
}

#[tokio::test]
async fn flow_refusal_keeps_recorded_stage_after_runner_lost_and_uses_latest_guest_tail() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run = persist_failure(
        &store,
        RunState::RecoveryBlocked,
        RunFailure::RunnerStageFailed { stage: shared_errors::MicroVmStage::Stream },
    )
    .await;
    write_tail(&store, directory.path(), &run, "older guest tail".to_owned()).await;
    let mut record = store.get_agent_run(run.run_id).await.expect("blocked run");
    record.run.revision += 1;
    record.run.updated_at_ms += 1;
    record.run.failure = Some(RunFailure::RunnerLost);
    let step = AgentRunStep {
        run_id: run.run_id,
        sequence: 3,
        event_sequence: 0,
        attempt: run.attempt,
        revision: record.run.revision,
        run_state: RunState::RecoveryBlocked,
        kind: RunStepKind::Reconcile,
        state: RunStepState::Failed,
        started_at_ms: record.run.updated_at_ms,
        finished_at_ms: Some(record.run.updated_at_ms),
        failure: Some(RunFailure::RunnerLost),
    };
    let run = store
        .transition_agent_run(run.run_id, run.revision, record, step)
        .await
        .expect("reconciled runner loss");
    write_tail(&store, directory.path(), &run, "newest guest tail".to_owned()).await;
    let detail = store
        .get_agent_run_detail(run.run_id, None, None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("retained failure population");
    assert_eq!(detail.steps.len(), 3);
    assert_eq!(detail.artifacts.len(), 2);
    let message = persisted_failed_run_error(&store, Some(directory.path()), &run)
        .await
        .expect("flow failure")
        .to_string();
    assert!(message.contains("runnerLost; failedStep=reconcile"));
    assert!(message.contains("recordedFailure=runnerStageFailed: {\"stage\":\"stream\"}"));
    assert!(message.contains("Guest tail: newest guest tail"));
    assert!(!message.contains("older guest tail"));
    store
        .write_agent_artifact(
            directory.path(),
            run.run_id,
            Some(3),
            format!("guest-serial-tail-{}-final", run.attempt.value()),
            b"final guest tail".to_vec(),
            run.updated_at_ms,
        )
        .await
        .expect("final retained guest serial tail");
    let detail = store
        .get_agent_run_detail(run.run_id, None, None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("final artifact population");
    assert_eq!(detail.artifacts.len(), 3);
    let message = persisted_failed_run_error(&store, Some(directory.path()), &run)
        .await
        .expect("final failure")
        .to_string();
    assert!(message.contains("Guest tail: final guest tail"));
    assert!(!message.contains("newest guest tail"));
}
