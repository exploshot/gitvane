use shared_errors::Error;
use shared_types::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunFailure, RunGroupId,
    RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition,
};
use workspace_runtime::flow_live::persisted_failed_run_error;

const RUN_HEX: &str = "0123456789abcdef0123456789abcdef";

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
async fn host_rejection_reaches_a_person_without_a_dump() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let cause = shared_errors::HostFailureCause::new(
        shared_errors::HostOperation::Scan,
        shared_errors::MicroVmStage::Mount,
        shared_errors::HostPredicate::GitDataLink,
    )
    .at_path(b"notes");
    let failure = RunFailure::RunnerHostRejected { cause: Box::new(cause) };
    let run = persist_failure(&store, RunState::Failed, failure).await;
    let error = persisted_failed_run_error(&store, Some(directory.path()), &run)
        .await
        .expect("flow failure");
    assert_eq!(
        error.to_string(),
        format!(
            "agent run {} failed: GitVane did not start the agent: the link `notes` points into \
             the Git data of the run",
            run.run_id.to_hex()
        )
    );
}
