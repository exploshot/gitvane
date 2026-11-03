use shared_errors::{AgentRunError, Error, FlowRejection};
use shared_types::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunFailure, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use workspace_runtime::flow_live::{failed_run_error, plan_review_error};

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
            "stagedBundleMismatch",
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
