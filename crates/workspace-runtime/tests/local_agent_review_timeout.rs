use agents::{
    LeaseService, RepositoryLeaseFence, RunTransition, SystemLeaseClock, apply_run_transition,
};
use git2::{Repository, Signature};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunOutput, AgentRunRequest, BoundedText,
    IsolationClass, RunAttempt, RunFailure, RunGroupId, RunKind, RunState, RunTerminal,
    WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::CliSessionId;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::local_agent_review::{ReviewRunPort, await_review_output};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const RUN_ID_BYTES: [u8; 16] = [7; 16];
const WAIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_secs(2);
const REVIEW_OUTPUT: &str = "validated review";
const TASK_REF: &str = "review-timeout-fixture";
const RUN_CAPACITY: usize = 1;
const INITIAL_REVIEW_REVISION: u64 = 1;
const FINISHED_REVIEW_REVISION: u64 = 2;
const SINGLE_CALL: usize = 1;
const FIRST_LEASE_FENCE: u64 = 1;

struct ScriptedReviewPort {
    states: Mutex<VecDeque<Result<AgentRun>>>,
    cancellations: Mutex<VecDeque<Result<AgentRun>>>,
    outputs: Mutex<VecDeque<Result<AgentRunOutput>>>,
    cancel_count: AtomicUsize,
    output_count: AtomicUsize,
}

impl ScriptedReviewPort {
    fn new(
        states: Vec<Result<AgentRun>>,
        cancellations: Vec<Result<AgentRun>>,
        outputs: Vec<Result<AgentRunOutput>>,
    ) -> Self {
        Self {
            states: Mutex::new(states.into()),
            cancellations: Mutex::new(cancellations.into()),
            outputs: Mutex::new(outputs.into()),
            cancel_count: AtomicUsize::new(0),
            output_count: AtomicUsize::new(0),
        }
    }

    fn cancellations(&self) -> usize {
        self.cancel_count.load(Ordering::Acquire)
    }

    fn output_reads(&self) -> usize {
        self.output_count.load(Ordering::Acquire)
    }
}

impl ReviewRunPort for ScriptedReviewPort {
    async fn get(&self, _run_id: AgentRunId) -> Result<AgentRun> {
        self.states.lock().expect("states lock").pop_front().expect("scripted state")
    }

    async fn cancel_review_run(&self, _run_id: AgentRunId) -> Result<AgentRun> {
        self.cancel_count.fetch_add(1, Ordering::AcqRel);
        self.cancellations
            .lock()
            .expect("cancellations lock")
            .pop_front()
            .expect("scripted cancellation")
    }

    async fn read_validated_output(&self, _run_id: AgentRunId) -> Result<AgentRunOutput> {
        self.output_count.fetch_add(1, Ordering::AcqRel);
        self.outputs.lock().expect("outputs lock").pop_front().expect("scripted output")
    }
}

fn run(state: RunState, revision: u64) -> AgentRun {
    let run_id = AgentRunId::from_bytes(RUN_ID_BYTES);
    AgentRun {
        run_id,
        run_group_id: RunGroupId::new(run_id.to_hex()).expect("run group"),
        repository_id: "/fixture".to_owned(),
        display_name: None,
        provider: None,
        ticket_ref: None,
        worktree_id: None,
        worktree_path: None,
        kind: RunKind::Reviewer,
        state,
        required_isolation: IsolationClass::MicroVm,
        actual_isolation: None,
        attempt: RunAttempt::new(1),
        revision,
        disposition: WorktreeDisposition::None,
        failure: match state {
            RunState::Failed => Some(RunFailure::RunnerFailed),
            RunState::RecoveryBlocked => Some(RunFailure::StopUnconfirmed),
            _ => None,
        },
        waiting_reset_at_ms: (state == RunState::WaitingForAccount).then_some(1),
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

fn output() -> AgentRunOutput {
    AgentRunOutput::new(
        BoundedText::new(REVIEW_OUTPUT.to_owned()).expect("bounded output"),
        Vec::new(),
        RunTerminal::Completed,
    )
    .expect("validated output")
}

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes(RUN_ID_BYTES)
}

async fn expire(port: Arc<ScriptedReviewPort>) -> Result<Option<String>> {
    let task =
        tokio::spawn(async move { await_review_output(port.as_ref(), run_id(), WAIT, POLL).await });
    tokio::task::yield_now().await;
    tokio::time::advance(WAIT).await;
    task.await.expect("review wait task")
}

#[tokio::test(start_paused = true)]
async fn queued_review_deadline_requests_cancellation() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Ok(run(RunState::Cancelled, 2))],
        Vec::new(),
    ));
    assert_eq!(expire(Arc::clone(&port)).await.expect("cancelled review"), None);
    assert_eq!(port.cancellations(), 1);
    assert_eq!(port.output_reads(), 0);
}

#[tokio::test(start_paused = true)]
async fn account_waiting_review_deadline_requests_cancellation() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::WaitingForAccount, 4))],
        vec![Ok(run(RunState::Cancelled, 5))],
        Vec::new(),
    ));
    assert_eq!(expire(Arc::clone(&port)).await.expect("cancelled review"), None);
    assert_eq!(port.cancellations(), 1);
}

#[tokio::test(start_paused = true)]
async fn running_review_deadline_requests_cancellation() {
    let pending_output = Error::AgentRun {
        reason: AgentRunError::ArtifactReferenceRequired { run_id: run_id().to_hex() },
    };
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Running, 4))],
        vec![Ok(run(RunState::Cancelled, 5))],
        vec![Err(pending_output)],
    ));
    assert_eq!(expire(Arc::clone(&port)).await.expect("cancelled review"), None);
    assert_eq!(port.cancellations(), 1);
    assert_eq!(port.output_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancelling_review_deadline_confirms_terminal_cancelled() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Cancelling, 4))],
        vec![Ok(run(RunState::Cancelled, 5))],
        Vec::new(),
    ));
    assert_eq!(expire(Arc::clone(&port)).await.expect("cancelled review"), None);
    assert_eq!(port.cancellations(), 1);
}

#[tokio::test(start_paused = true)]
async fn completion_at_deadline_reads_validated_output_after_cancel_race() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Ok(run(RunState::Completed, 2))],
        vec![Ok(output())],
    ));
    assert_eq!(
        expire(Arc::clone(&port)).await.expect("completed review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), 1);
    assert_eq!(port.output_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn completion_at_deadline_uses_validated_running_output_once() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Running, 1))],
        vec![Ok(run(RunState::Completed, 2))],
        vec![Ok(output())],
    ));
    assert_eq!(
        expire(Arc::clone(&port)).await.expect("completed review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), 1);
    assert_eq!(port.output_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn idle_at_deadline_reads_validated_output_after_cancel_race() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, INITIAL_REVIEW_REVISION))],
        vec![Ok(run(RunState::Idle, FINISHED_REVIEW_REVISION))],
        vec![Ok(output())],
    ));
    assert_eq!(
        expire(Arc::clone(&port)).await.expect("idle review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), SINGLE_CALL);
    assert_eq!(port.output_reads(), SINGLE_CALL);
}

#[tokio::test(start_paused = true)]
async fn idle_at_deadline_uses_validated_running_output_once() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Running, INITIAL_REVIEW_REVISION))],
        vec![Ok(run(RunState::Idle, FINISHED_REVIEW_REVISION))],
        vec![Ok(output())],
    ));
    assert_eq!(
        expire(Arc::clone(&port)).await.expect("idle review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), SINGLE_CALL);
    assert_eq!(port.output_reads(), SINGLE_CALL);
}

#[tokio::test(start_paused = true)]
async fn failure_during_cancellation_propagates_run_failure() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Ok(run(RunState::Failed, 2))],
        Vec::new(),
    ));
    assert!(expire(Arc::clone(&port)).await.is_err());
    assert_eq!(port.cancellations(), 1);
    assert_eq!(port.output_reads(), 0);
}

#[tokio::test(start_paused = true)]
async fn revision_conflict_retries_with_current_run() {
    let conflict =
        Error::AgentRun { reason: AgentRunError::RevisionConflict { run_id: run_id().to_hex() } };
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Err(conflict), Ok(run(RunState::Cancelled, 3))],
        Vec::new(),
    ));
    assert_eq!(expire(Arc::clone(&port)).await.expect("cancelled review"), None);
    assert_eq!(port.cancellations(), 2);
}

#[tokio::test(start_paused = true)]
async fn admitted_revision_race_retries_with_current_run() {
    let admitted =
        Error::AgentRun { reason: AgentRunError::AlreadyAdmitted { run_id: run_id().to_hex() } };
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Err(admitted), Ok(run(RunState::Cancelled, 3))],
        Vec::new(),
    ));
    assert_eq!(expire(Arc::clone(&port)).await.expect("cancelled review"), None);
    assert_eq!(port.cancellations(), 2);
}

#[tokio::test(start_paused = true)]
async fn repeated_revision_conflicts_return_stop_unconfirmed() {
    let conflict = || Error::AgentRun {
        reason: AgentRunError::RevisionConflict { run_id: run_id().to_hex() },
    };
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Err(conflict()), Err(conflict()), Err(conflict())],
        Vec::new(),
    ));
    let error = expire(Arc::clone(&port)).await.expect_err("stop remains unconfirmed");
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id: id } }
            if id == &run_id().to_hex()
    ));
    assert_eq!(port.cancellations(), 3);
}

#[tokio::test(start_paused = true)]
async fn recovery_blocked_cancel_response_is_not_success() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Ok(run(RunState::RecoveryBlocked, 2))],
        Vec::new(),
    ));
    let error = expire(Arc::clone(&port)).await.expect_err("stop remains unconfirmed");
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id: id } }
            if id == &run_id().to_hex()
    ));
    assert_eq!(port.cancellations(), 1);
}

#[tokio::test(start_paused = true)]
async fn nonterminal_cancel_response_is_not_success() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Ok(run(RunState::Cancelling, 2))],
        Vec::new(),
    ));
    let error = expire(Arc::clone(&port)).await.expect_err("stop remains unconfirmed");
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id: id } }
            if id == &run_id().to_hex()
    ));
    assert_eq!(port.cancellations(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancellation_error_preserves_cause_and_pending_run_id() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Ok(run(RunState::Queued, 1))],
        vec![Err(Error::AgentRun { reason: AgentRunError::Persistence })],
        Vec::new(),
    ));
    let error = expire(Arc::clone(&port)).await.expect_err("stop remains unconfirmed");
    assert!(matches!(
        error.root_cause(),
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id: id } }
            if id == &run_id().to_hex()
    ));
    assert!(matches!(
        error.cleanup(),
        Some(Error::AgentRun { reason: AgentRunError::Persistence })
    ));
    assert_eq!(port.cancellations(), 1);
}

#[tokio::test(start_paused = true)]
async fn polling_error_attempts_cancellation_and_preserves_original_error() {
    let port = Arc::new(ScriptedReviewPort::new(
        vec![Err(Error::AgentRun { reason: AgentRunError::Persistence })],
        vec![Ok(run(RunState::Cancelled, 2))],
        Vec::new(),
    ));
    let error =
        await_review_output(port.as_ref(), run_id(), WAIT, POLL).await.expect_err("polling failed");
    assert!(matches!(error.root_cause(), Error::AgentRun { reason: AgentRunError::Persistence }));
    assert_eq!(port.cancellations(), 1);
}

#[tokio::test(start_paused = true)]
async fn completed_review_is_read_without_cancellation() {
    let port = ScriptedReviewPort::new(
        vec![Ok(run(RunState::Completed, 2))],
        Vec::new(),
        vec![Ok(output())],
    );
    assert_eq!(
        await_review_output(&port, run_id(), WAIT, POLL).await.expect("completed review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), 0);
    assert_eq!(port.output_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn idle_review_is_read_without_cancellation() {
    let port =
        ScriptedReviewPort::new(vec![Ok(run(RunState::Idle, 2))], Vec::new(), vec![Ok(output())]);
    assert_eq!(
        await_review_output(&port, run_id(), WAIT, POLL).await.expect("idle review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), 0);
    assert_eq!(port.output_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn idle_review_uses_validated_running_output_once() {
    let port = ScriptedReviewPort::new(
        vec![Ok(run(RunState::Running, 1)), Ok(run(RunState::Idle, 2))],
        Vec::new(),
        vec![Ok(output())],
    );
    assert_eq!(
        await_review_output(&port, run_id(), WAIT + POLL, POLL).await.expect("idle review"),
        Some(REVIEW_OUTPUT.to_owned())
    );
    assert_eq!(port.cancellations(), 0);
    assert_eq!(port.output_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn failed_review_is_reported_without_cancellation() {
    let port = ScriptedReviewPort::new(vec![Ok(run(RunState::Failed, 2))], Vec::new(), Vec::new());
    assert!(await_review_output(&port, run_id(), WAIT, POLL).await.is_err());
    assert_eq!(port.cancellations(), 0);
}

#[tokio::test(start_paused = true)]
async fn cancelled_review_is_reported_without_recancellation() {
    let port =
        ScriptedReviewPort::new(vec![Ok(run(RunState::Cancelled, 2))], Vec::new(), Vec::new());
    assert_eq!(await_review_output(&port, run_id(), WAIT, POLL).await.expect("cancelled"), None);
    assert_eq!(port.cancellations(), 0);
}

async fn queued_review_fixture() -> (tempfile::TempDir, RunServices, Arc<store::SqlStore>, AgentRun)
{
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repository = Repository::init(&repository_path).expect("repository");
    let signature = Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    let repository_path = repository_path.canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository_path).expect("repository identity"),
            &repository_path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("store"));
    let leases = Arc::new(
        LeaseService::new(RUN_CAPACITY, Arc::new(SystemLeaseClock::default())).expect("leases"),
    );
    let mut launch = RunLaunchConfig::default();
    launch.register_local_task_ref(TASK_REF.to_owned()).expect("task reference");
    let services = RunServices::new_isolated_no_accounts(
        scope,
        Arc::clone(&store),
        GitScheduler::new(Default::default()).expect("scheduler"),
        leases,
        RUN_CAPACITY,
        launch,
    )
    .expect("run services");
    services.reconcile().await.expect("reconcile");
    let request = AgentRunRequest::new(
        run_id(),
        repository_path.to_str().expect("repository text").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(
            BoundedText::new("review the queued run".to_owned()).expect("instructions"),
            Vec::new(),
        )
        .expect("run input"),
    )
    .expect("request");
    let queued = services.admit_queued_for_test(request).await.expect("queued run");
    assert_eq!(queued.state, RunState::Queued);
    (scratch, services, store, queued)
}

#[tokio::test(start_paused = true)]
async fn real_queued_run_uses_shared_review_deadline_cancellation() {
    let (_scratch, services, store, queued) = queued_review_fixture().await;
    let services = Arc::new(services);
    let task_services = Arc::clone(&services);
    let wait_task = tokio::spawn(async move {
        await_review_output(task_services.as_ref(), run_id(), WAIT, POLL).await
    });
    tokio::task::yield_now().await;
    tokio::time::advance(WAIT).await;
    assert_eq!(wait_task.await.expect("wait task").expect("cancelled review"), None);
    let stored = store.get_agent_run(run_id()).await.expect("durable run");
    assert_eq!(stored.run.state, RunState::Cancelled);
    assert!(stored.run.revision > queued.revision);
    let controls = services.control_requests_for_test();
    let controls = controls.borrow();
    assert!(!controls.is_empty());
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0], run_id());
}

#[tokio::test]
async fn real_idle_run_survives_review_deadline_cancellation() {
    let (_scratch, services, store, queued) = queued_review_fixture().await;
    let mut current = store.get_agent_run(queued.run_id).await.expect("queued record");
    let identity = git_engine::create_agent_worktree(
        current.source_worktree_path.as_deref().expect("source worktree"),
        queued.run_id,
        WorktreeId::generate().expect("worktree ID"),
    )
    .expect("review worktree");
    for transition in [
        RunTransition::Prepare {
            lease_id: queued.run_id.to_hex(),
            fence: RepositoryLeaseFence::new(FIRST_LEASE_FENCE).expect("lease fence"),
            owner_instance_id: TASK_REF.to_owned(),
        },
        RunTransition::WorktreeCreated(identity),
        RunTransition::Started(IsolationClass::DirectProcess),
        RunTransition::Idle {
            session_id: CliSessionId::new(queued.run_id.to_hex()).expect("session ID"),
        },
    ] {
        let (next, step) = apply_run_transition(&current, &transition, current.run.updated_at_ms)
            .expect("review transition");
        store
            .transition_agent_run(queued.run_id, current.run.revision, next.clone(), step)
            .await
            .expect("persist review transition");
        current = next;
    }
    assert_eq!(current.run.state, RunState::Idle);
    let settled = ReviewRunPort::cancel_review_run(&services, queued.run_id)
        .await
        .expect("settled idle review");
    assert_eq!(settled, current.run);
    let stored = store.get_agent_run(queued.run_id).await.expect("preserved idle record");
    assert_eq!(stored, current);
}
