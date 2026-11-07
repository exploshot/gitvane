use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, LeaseError, LeaseId, LeaseService,
    MAX_LIMIT_ATTEMPTS, PublicationPermit, RETAINED_AUTHOR_WORKTREE_LIMIT, ReconcileObservation,
    RepositoryLeaseControlRecord, RepositoryLeaseFence, RepositoryLeaseGrant,
    RepositoryLeaseHolder, RepositoryLeasePermit, RepositoryLeaseScope, RepositoryLeaseStatus,
    RunContext, RunHandle, RunLaunch, RunLifecycle, RunStartFence, RunTransition, RunnerLiveness,
    RunnerStopReport, SystemLeaseClock, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile, WorkerTiming, WorktreeAuthority, apply_run_transition,
};
use git_engine::AgentWorktreeIdentity;
use shared_errors::{
    AgentRunError, Error, HostFailureCause, HostOperation, HostPredicate, MicroVmStage,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, BoundedText, IsolationClass, RunAttempt, RunFailure,
    RunGroupId, RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::CliSessionId;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use store::{AgentRunRecord, open_app_sql_store};

struct AllowRunStartFence;

impl RunStartFence for AllowRunStartFence {
    fn publish(
        &self,
        operation: &mut dyn FnMut() -> shared_errors::Result<()>,
    ) -> shared_errors::Result<()> {
        operation()
    }
}

const FIRST_TIME: i64 = 100;
const NEXT_TIME: i64 = 101;
const FIRST_FENCE: u64 = 1;
const NEXT_FENCE: u64 = 2;
const CLI_FAILURE_EXIT_CODE: i32 = 2;
const STATE_COUNT: usize = 12;
const EVENT_COUNT: usize = 16;
const LEGAL_COUNT: usize = 43;
const ILLEGAL_COUNT: usize = STATE_COUNT * EVENT_COUNT - LEGAL_COUNT;
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const OWNER: &str = "agent";
const TASK: &str = "task";
const RESUME_SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";
const REPOSITORY_ID: &str = "/repository/common";
const WORKTREE_PATH: &str = "/repository/runs/00000000000000000000000000000001";
const WORKTREE_CHECKOUT_PATH: &str = "/repository/runs/00000000000000000000000000000001/checkout";
const CHECKOUT_DIRECTORY: &str = "checkout";
const CLI_SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
const OTHER_RUN_ID_BYTES: [u8; 16] = [3; 16];
const FILTERED_FILE: &str = "payload.bin";
const FILTER_ATTRIBUTES: &str = "*.bin filter=fixture\n";
const FILTER_SMUDGE_CONFIG: &str = "filter.fixture.smudge";
const FILTER_SMUDGE_COMMAND: &str = "cat";
const FILTER_DRIVER: &str = "fixture";
const FILTERED_PATH_COUNT: usize = 1;
const INITIAL_FILE: &str = "README.md";
const INITIAL_CONTENT: &str = "initial\n";
const INITIAL_COMMIT_MESSAGE: &str = "initial";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const WORKER_EXECUTABLE: &str = "/bin/sh";
const WORKER_CAPACITY: usize = 1;
const FAILED_RUN_EXIT_CODE: i32 = 1;
const OUTPUT_CAPACITY: usize = 4;
const WORKER_TTL: Duration = Duration::from_secs(10);
const WORKER_HEARTBEAT: Duration = Duration::from_secs(1);

#[test]
fn parent_flow_end_atomically_retires_idle_session_and_retains_worktree() {
    let mut idle = record(RunState::Idle, REPOSITORY_ID, Some(WORKTREE_PATH));
    idle.owner_instance_id = None;
    let (ended, step) = apply_run_transition(&idle, &RunTransition::ParentFlowEnded, NEXT_TIME)
        .expect("retire orphaned planner");
    assert_eq!(ended.run.state, RunState::Failed);
    assert_eq!(ended.run.failure, Some(RunFailure::ParentFlowEnded));
    assert_eq!(ended.run.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(ended.run.worktree_id, idle.run.worktree_id);
    assert_eq!(ended.run.worktree_path, idle.run.worktree_path);
    assert_eq!(ended.resume_session_id, None);
    assert_eq!(ended.ended_at_ms, Some(NEXT_TIME));
    assert_eq!(step.kind, RunStepKind::Reconcile);
    assert_eq!(step.failure, Some(RunFailure::ParentFlowEnded));
    assert!(apply_run_transition(&ended, &RunTransition::ParentFlowEnded, NEXT_TIME).is_err());
}

#[test]
fn parent_flow_end_refuses_paused_owned_and_nonlocal_runs() {
    let mut idle = record(RunState::Idle, REPOSITORY_ID, Some(WORKTREE_PATH));
    assert!(apply_run_transition(&idle, &RunTransition::ParentFlowEnded, NEXT_TIME).is_err());
    idle.owner_instance_id = None;
    idle.run.kind = RunKind::Author;
    assert!(apply_run_transition(&idle, &RunTransition::ParentFlowEnded, NEXT_TIME).is_err());
    idle.run.kind = RunKind::LocalTask;
    idle.run.state = RunState::Paused;
    assert!(apply_run_transition(&idle, &RunTransition::ParentFlowEnded, NEXT_TIME).is_err());
}

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([1; 16])
}

fn worktree_id() -> WorktreeId {
    WorktreeId::from_bytes([2; 16])
}

fn record(state: RunState, repository_id: &str, worktree_path: Option<&str>) -> AgentRunRecord {
    let worktree_id = worktree_path.map(|_| worktree_id());
    AgentRunRecord {
        run: AgentRun {
            run_id: run_id(),
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: repository_id.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id,
            worktree_path: worktree_path.map(str::to_owned),
            kind: RunKind::LocalTask,
            state,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: worktree_id.map(|_| IsolationClass::DirectProcess),
            attempt: RunAttempt::new(if state == RunState::Queued { 0 } else { 1 }),
            revision: 0,
            disposition: if worktree_id.is_some() {
                WorktreeDisposition::Active
            } else {
                WorktreeDisposition::None
            },
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: FIRST_TIME,
            updated_at_ms: FIRST_TIME,
        },
        resume_session_id: if state == RunState::Idle {
            Some(CliSessionId::new(CLI_SESSION.to_owned()).expect("session ID"))
        } else {
            None
        },
        source_worktree_path: None,
        task_ref: TASK.to_owned(),
        input: None,
        worktree_admin_identity: worktree_id.map(|_| admin_identity()),
        lease_id: if state == RunState::Queued { None } else { Some(LEASE_ID.to_owned()) },
        lease_fence: if state == RunState::Queued { None } else { Some(FIRST_FENCE) },
        owner_instance_id: if state == RunState::Queued { None } else { Some(OWNER.to_owned()) },
        ended_at_ms: None,
    }
}

fn admin_identity() -> String {
    format!("gitvane-agent-{}-{}", run_id(), worktree_id())
}

fn identity(repository_id: &str, worktree_path: &str) -> AgentWorktreeIdentity {
    AgentWorktreeIdentity {
        repository_id: repository_id.to_owned(),
        worktree_id: worktree_id(),
        canonical_path: PathBuf::from(worktree_path),
        admin_identity: admin_identity(),
    }
}

fn events() -> Vec<RunTransition> {
    vec![
        RunTransition::Prepare {
            lease_id: LEASE_ID.to_owned(),
            fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
            owner_instance_id: OWNER.to_owned(),
        },
        RunTransition::WorktreeCreated(identity(REPOSITORY_ID, WORKTREE_CHECKOUT_PATH)),
        RunTransition::Started(IsolationClass::DirectProcess),
        RunTransition::PauseRequested,
        RunTransition::Paused,
        RunTransition::ResumeQueued,
        RunTransition::CancelRequested,
        RunTransition::Cancelled,
        RunTransition::Completed,
        RunTransition::Failed(RunFailure::RunnerLost),
        RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
        RunTransition::Requeued,
        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
        RunTransition::WorktreeRecovered {
            identity: identity(REPOSITORY_ID, WORKTREE_CHECKOUT_PATH),
            lease_id: LEASE_ID.to_owned(),
            fence: RepositoryLeaseFence::new(NEXT_FENCE).expect("fence"),
            owner_instance_id: OWNER.to_owned(),
        },
        RunTransition::Idle {
            session_id: CliSessionId::new(CLI_SESSION.to_owned()).expect("session ID"),
        },
        RunTransition::EgressDenied,
    ]
}

fn allowed(state: RunState, event: usize) -> bool {
    use RunState::*;
    match state {
        Queued => matches!(event, 0 | 6 | 7 | 9 | 10 | 11),
        WaitingForAccount => matches!(event, 6 | 9),
        Preparing => matches!(event, 1 | 2 | 6 | 9 | 10 | 13),
        Running => matches!(event, 3 | 6 | 8 | 9 | 10 | 14 | 15),
        Idle => matches!(event, 5 | 6 | 9 | 10),
        Pausing => matches!(event, 4 | 9 | 10),
        Paused => matches!(event, 5 | 6 | 9 | 10),
        Cancelling => matches!(event, 7 | 9 | 10),
        Completed | Failed | Cancelled => event == 12,
        RecoveryBlocked => matches!(event, 6 | 9 | 10 | 11 | 13),
    }
}

#[test]
fn egress_denial_advances_a_running_run_with_a_durable_step() {
    let running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    let (next, step) =
        apply_run_transition(&running, &RunTransition::EgressDenied, NEXT_TIME).expect("denial");
    assert_eq!(next.run.state, RunState::Running);
    assert_eq!(next.run.revision, running.run.revision + 1);
    assert_eq!(step.kind, RunStepKind::EgressDenied);
    assert_eq!(step.revision, next.run.revision);
}

#[test]
fn transition_matrix_covers_every_state_and_event() {
    let states = [
        RunState::Queued,
        RunState::WaitingForAccount,
        RunState::Preparing,
        RunState::Running,
        RunState::Idle,
        RunState::Pausing,
        RunState::Paused,
        RunState::Cancelling,
        RunState::Completed,
        RunState::Failed,
        RunState::Cancelled,
        RunState::RecoveryBlocked,
    ];
    let events = events();
    assert_eq!(states.len(), STATE_COUNT);
    assert_eq!(events.len(), EVENT_COUNT);
    let population = states.len() * events.len();
    assert_eq!(population, STATE_COUNT * EVENT_COUNT);
    let mut legal = 0;
    let mut illegal = 0;
    for state in states {
        for (index, event) in events.iter().enumerate() {
            let worktree_path = if state == RunState::Queued
                || (state == RunState::Preparing && matches!(index, 1 | 13))
                || (state == RunState::RecoveryBlocked && index == 13)
            {
                None
            } else {
                Some(WORKTREE_CHECKOUT_PATH)
            };
            let current = record(state, REPOSITORY_ID, worktree_path);
            let result = apply_run_transition(&current, event, NEXT_TIME);
            if allowed(state, index) {
                let (next, step) = result.expect("legal transition");
                assert_eq!(next.run.revision, current.run.revision + 1);
                assert_eq!(step.run_state, next.run.state);
                legal += 1;
            } else {
                assert!(matches!(
                    result,
                    Err(Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } })
                ));
                illegal += 1;
            }
        }
    }
    assert_eq!(legal, LEGAL_COUNT);
    assert_eq!(illegal, ILLEGAL_COUNT);
    assert_eq!(legal + illegal, population);
}

#[test]
fn waiting_run_failure_clears_reset_and_resume_session() {
    let mut current = record(RunState::WaitingForAccount, REPOSITORY_ID, None);
    current.run.waiting_reset_at_ms = Some(NEXT_TIME);
    current.resume_session_id =
        Some(CliSessionId::new(RESUME_SESSION_ID.to_owned()).expect("resume session"));
    current.lease_id = None;
    current.lease_fence = None;
    current.owner_instance_id = None;
    let (failed, step) =
        apply_run_transition(&current, &RunTransition::Failed(RunFailure::Admission), NEXT_TIME)
            .expect("waiting failure");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(RunFailure::Admission));
    assert!(failed.run.waiting_reset_at_ms.is_none());
    assert!(failed.resume_session_id.is_none());
    assert_eq!(step.kind, RunStepKind::Reconcile);
}

#[test]
fn idle_transition_releases_previous_owner() {
    let current = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    let (idle, _) = apply_run_transition(
        &current,
        &RunTransition::Idle {
            session_id: CliSessionId::new(CLI_SESSION.to_owned()).expect("session ID"),
        },
        NEXT_TIME,
    )
    .expect("idle transition");
    assert_eq!(idle.run.state, RunState::Idle);
    assert_eq!(idle.owner_instance_id, None);
}

struct TestPublication;

impl PublicationPermit for TestPublication {
    fn checkpoint(&self) -> Result<(), LeaseError> {
        Ok(())
    }

    fn release(self) -> Result<(), LeaseError> {
        Ok(())
    }
}

struct TestPermit(RepositoryLeaseGrant, bool);

impl RepositoryLeasePermit for TestPermit {
    type Publication<'permit>
        = TestPublication
    where
        Self: 'permit;

    fn grant(&self) -> &RepositoryLeaseGrant {
        &self.0
    }

    fn enter_publication(&self) -> Result<Self::Publication<'_>, LeaseError> {
        if self.1 { Ok(TestPublication) } else { Err(LeaseError::Fenced) }
    }

    fn release(self) -> Result<(), LeaseError> {
        Ok(())
    }
}

fn permit(repository_id: &Path, worktree_path: &Path, fence: u64) -> TestPermit {
    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex(LEASE_ID).expect("lease ID"),
        OWNER.to_owned(),
        TASK.to_owned(),
    )
    .expect("holder");
    let control = RepositoryLeaseControlRecord::new(
        holder,
        worktree_path.to_path_buf(),
        RepositoryLeaseFence::new(fence).expect("fence"),
        RepositoryLeaseStatus::Active,
    )
    .expect("control record");
    TestPermit(
        RepositoryLeaseGrant::new(repository_id.to_path_buf(), control).expect("grant"),
        true,
    )
}

fn lifecycle(store: Arc<store::SqlStore>) -> RunLifecycle {
    let leases = Arc::new(
        LeaseService::new(1, Arc::new(SystemLeaseClock::default())).expect("lease service"),
    );
    RunLifecycle::new(Arc::clone(&store), Arc::new(DirectProcessRunner::new(leases, store)))
}

struct FencedRunner(IsolationClass);

impl AgentRunner for FencedRunner {
    fn isolation(&self) -> IsolationClass {
        self.0
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        Box::pin(async move {
            Err(Error::AgentRun {
                reason: AgentRunError::RunnerLost { run_id: context.run_id.to_hex() },
            })
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        let run_id = handle.run_id();
        Box::pin(async move {
            Err(Error::AgentRun { reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() } })
        })
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        let run_id = handle.run_id();
        Box::pin(async move {
            Err(Error::AgentRun { reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() } })
        })
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async move {
            Ok(Some(agents::RunnerStopProof::observed_exit_for_test(run_id, attempt, fence)))
        })
    }
}

struct CompletionRetryRunner {
    attempts: Arc<AtomicUsize>,
}

struct TransitionConflictRunner {
    store: Arc<store::SqlStore>,
    injected: Arc<AtomicBool>,
    retired: Arc<AtomicBool>,
}

impl AgentRunner for TransitionConflictRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::DirectProcess
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        FencedRunner(self.isolation()).start(context)
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        FencedRunner(self.isolation()).inspect(handle)
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        FencedRunner(self.isolation()).stop(handle)
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        let store = Arc::clone(&self.store);
        let injected = Arc::clone(&self.injected);
        let retired = Arc::clone(&self.retired);
        Box::pin(async move {
            if !injected.swap(true, Ordering::AcqRel) {
                let current = store.get_agent_run(run_id).await?;
                let (next, step) = apply_run_transition(
                    &current,
                    &RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    NEXT_TIME,
                )?;
                store.transition_agent_run(run_id, current.run.revision, next, step).await?;
            }
            Ok((!retired.load(Ordering::Acquire))
                .then(|| agents::RunnerStopProof::observed_exit_for_test(run_id, attempt, fence)))
        })
    }

    fn complete_recovery(&self, proof: agents::RunnerStopProof) -> AgentRunFuture<()> {
        let store = Arc::clone(&self.store);
        let retired = Arc::clone(&self.retired);
        Box::pin(async move {
            let current = store.get_agent_run(run_id()).await?;
            assert_eq!(current.run.state, RunState::Failed);
            assert!(proof.matches_attempt(
                current.run.run_id,
                current.run.attempt,
                RepositoryLeaseFence::new(FIRST_FENCE).expect("fence")
            ));
            retired.store(true, Ordering::Release);
            Ok(())
        })
    }
}

impl AgentRunner for CompletionRetryRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::DirectProcess
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        FencedRunner(self.isolation()).start(context)
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        FencedRunner(self.isolation()).inspect(handle)
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        FencedRunner(self.isolation()).stop(handle)
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        FencedRunner(self.isolation()).recover_lost(run_id, attempt, fence)
    }

    fn complete_recovery(&self, _proof: agents::RunnerStopProof) -> AgentRunFuture<()> {
        let attempt = self.attempts.fetch_add(1, Ordering::AcqRel);
        Box::pin(async move {
            if attempt == 0 {
                Err(Error::AgentRun { reason: AgentRunError::Persistence })
            } else {
                Ok(())
            }
        })
    }
}

fn fenced_lifecycle(store: Arc<store::SqlStore>) -> RunLifecycle {
    RunLifecycle::new(store, Arc::new(FencedRunner(IsolationClass::DirectProcess)))
}

struct TestWorktreeAuthority {
    path: PathBuf,
    common: PathBuf,
}

impl WorktreeAuthority for TestWorktreeAuthority {
    fn canonical_path(&self) -> &Path {
        &self.path
    }

    fn common_repository_path(&self) -> &Path {
        &self.common
    }

    fn validate(&self) -> agents::LeaseResult<()> {
        Ok(())
    }

    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
}

#[tokio::test]
async fn filtered_worktree_refuses_both_runner_isolation_classes_before_launch() {
    let classes = [IsolationClass::DirectProcess, IsolationClass::MicroVm];
    assert!(!classes.is_empty());
    for isolation in classes {
        let scratch = tempfile::tempdir().expect("scratch");
        let repository_path = scratch.path().join("repository");
        let repository = git2::Repository::init(&repository_path).expect("repository");
        std::fs::write(repository_path.join(INITIAL_FILE), INITIAL_CONTENT).expect("initial file");
        let mut index = repository.index().expect("index");
        index.add_path(Path::new(INITIAL_FILE)).expect("initial stage");
        index.write().expect("index write");
        let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
        let author = git2::Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("author");
        repository
            .commit(Some("HEAD"), &author, &author, INITIAL_COMMIT_MESSAGE, &tree, &[])
            .expect("initial commit");
        let common = repository.commondir().canonicalize().expect("common directory");
        let repository_text = repository_path.to_str().expect("repository path");
        let mut initial = record(RunState::Queued, common.to_str().expect("common path"), None);
        initial.run.required_isolation = isolation;
        let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
        store.insert_agent_run(initial).await.expect("insert run");
        let lease_path = common.join(git_engine::AGENT_WORKTREE_DIRECTORY).join(run_id().to_hex());
        let lease = Arc::new(permit(&common, &lease_path, FIRST_FENCE));
        let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FencedRunner(isolation)));
        let prepared = lifecycle
            .prepare(run_id(), 0, lease.as_ref(), NEXT_TIME, WORKER_CAPACITY, OUTPUT_CAPACITY)
            .await
            .expect("prepare");
        let created = lifecycle
            .create_worktree(
                run_id(),
                prepared.run.revision,
                RepositoryLeaseScope { repository_path: repository_text, permit: &lease },
                worktree_id(),
                NEXT_TIME,
            )
            .await
            .expect("create worktree");
        let worktree =
            git_engine::identify_agent_worktree(repository_text, run_id()).expect("identity");
        std::fs::write(worktree.canonical_path.join(".gitattributes"), FILTER_ATTRIBUTES)
            .expect("attributes");
        std::fs::write(worktree.canonical_path.join(FILTERED_FILE), INITIAL_CONTENT)
            .expect("filtered payload");
        let checkout = git2::Repository::open(&worktree.canonical_path).expect("checkout");
        let mut index = checkout.index().expect("checkout index");
        index.add_path(Path::new(FILTERED_FILE)).expect("filtered stage");
        index.write().expect("checkout index write");
        checkout
            .config()
            .expect("checkout config")
            .set_str(FILTER_SMUDGE_CONFIG, FILTER_SMUDGE_COMMAND)
            .expect("filter config");
        let service = Arc::new(
            LeaseService::new(WORKER_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        let worktree_handle = service
            .register_worktree(Arc::new(TestWorktreeAuthority {
                path: worktree.canonical_path.clone(),
                common,
            }))
            .expect("worktree handle");
        let context = RunContext {
            run_id: run_id(),
            attempt: created.run.attempt,
            worktree,
            required_isolation: isolation,
            lease_fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
            launch_fence: Arc::new(AllowRunStartFence),
            repository_path: repository_text.to_owned(),
            worktree_handle,
            account_lease: None,
            egress_account_id: None,
            owner: OWNER.to_owned(),
            task: TASK.to_owned(),
            input: AgentRunInput::new(
                BoundedText::new(TASK.to_owned()).expect("task text"),
                Vec::new(),
            )
            .expect("run input"),
            timing: WorkerTiming { ttl: WORKER_TTL, heartbeat_interval: WORKER_HEARTBEAT },
            launch: RunLaunch::HostProcess(WorkerProcessLaunch {
                profile: Arc::new(
                    WorkerProcessProfile::new(
                        PathBuf::from(WORKER_EXECUTABLE),
                        Vec::new(),
                        Vec::new(),
                    )
                    .expect("worker profile"),
                ),
                input: None,
                limits: WorkerProcessLimits {
                    max_runtime: WORKER_TTL,
                    termination_grace: WORKER_HEARTBEAT,
                    drain_deadline: WORKER_HEARTBEAT,
                    output_updates: OUTPUT_CAPACITY,
                },
            }),
            lane_launch: None,
            guest_mcp: None,
            environment: None,
            restored_environment_key: None,
        };
        assert!(matches!(
            lifecycle.start(run_id(), created.run.revision, &lease, context, NEXT_TIME).await,
            Err(Error::AgentRun {
                reason: AgentRunError::FilteredWorktreeUnavailable { driver, path_count }
            }) if driver == FILTER_DRIVER && path_count == FILTERED_PATH_COUNT
        ));
        let failed = store.get_agent_run(run_id()).await.expect("failed run");
        assert_eq!(failed.run.state, RunState::Failed);
        assert_eq!(failed.run.failure, Some(RunFailure::IsolationUnavailable));
    }
}

async fn fixture_transition(
    store: &store::SqlStore,
    revision: u64,
    transition: RunTransition,
    now_ms: i64,
) -> Result<AgentRunRecord, Error> {
    let current = store.get_agent_run(run_id()).await?;
    let (next, step) = apply_run_transition(&current, &transition, now_ms)?;
    store.transition_agent_run(run_id(), revision, next.clone(), step).await?;
    Ok(next)
}

async fn insert_completed_author_run(
    store: &store::SqlStore,
    run_id: AgentRunId,
    identity: AgentWorktreeIdentity,
    created_at_ms: i64,
    disposition: WorktreeDisposition,
) {
    let mut current = record(RunState::Queued, &identity.repository_id, None);
    current.run.run_id = run_id;
    current.run.kind = RunKind::Author;
    current.run.created_at_ms = created_at_ms;
    current.run.updated_at_ms = created_at_ms;
    store.insert_agent_run(current.clone()).await.expect("queued author run inserts");
    let transitions = [
        RunTransition::Prepare {
            lease_id: LEASE_ID.to_owned(),
            fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
            owner_instance_id: OWNER.to_owned(),
        },
        RunTransition::WorktreeCreated(identity),
        RunTransition::Started(IsolationClass::DirectProcess),
        RunTransition::Completed,
    ];
    for transition in transitions {
        let (next, step) = apply_run_transition(&current, &transition, created_at_ms)
            .expect("legal author transition");
        store
            .transition_agent_run(run_id, current.run.revision, next.clone(), step)
            .await
            .expect("author transition persists");
        current = next;
    }
    if disposition != WorktreeDisposition::Active {
        let (next, step) =
            apply_run_transition(&current, &RunTransition::Cleanup(disposition), created_at_ms)
                .expect("legal author cleanup");
        store
            .transition_agent_run(run_id, current.run.revision, next, step)
            .await
            .expect("author cleanup persists");
    }
}

#[tokio::test]
async fn store_conflict_and_cancel_intent_are_typed_and_idempotent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let record = record(RunState::Queued, REPOSITORY_ID, None);
    store.insert_agent_run(record).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let active =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    assert_eq!(active.run.state, RunState::Preparing);
    assert!(matches!(
        fixture_transition(&store, 0, RunTransition::CancelRequested, NEXT_TIME).await,
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));
    let lease = permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), FIRST_FENCE);
    let cancelled = lifecycle
        .cancel(run_id(), active.run.revision, &lease, None, NEXT_TIME)
        .await
        .expect("cancelled");
    assert_eq!(cancelled.run.state, RunState::Cancelled);
    let repeated = lifecycle
        .cancel(run_id(), cancelled.run.revision, &lease, None, NEXT_TIME)
        .await
        .expect("idempotent cancel");
    assert_eq!(repeated.run.revision, cancelled.run.revision);
    let steps = store.list_agent_run_steps(run_id(), 0, 10).await.expect("steps");
    assert_eq!(steps.len(), 4);
}

#[tokio::test]
async fn another_runs_lease_cannot_create_worktree() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let repository_id = repository.commondir().canonicalize().expect("common dir");
    let root = repository_id.join(git_engine::AGENT_WORKTREE_DIRECTORY);
    let other_run_id = AgentRunId::from_bytes(OTHER_RUN_ID_BYTES);
    let other_path = root.join(other_run_id.to_hex());
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let repository_id_text = repository_id.to_str().expect("repository identity");
    store
        .insert_agent_run(record(RunState::Queued, repository_id_text, None))
        .await
        .expect("insert run");
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare run");
    let lease = Arc::new(permit(&repository_id, &other_path, FIRST_FENCE));
    let lifecycle = lifecycle(Arc::clone(&store));
    assert!(matches!(
        lifecycle
            .create_worktree(
                run_id(),
                prepared.run.revision,
                RepositoryLeaseScope {
                    repository_path: repository_path.to_str().expect("repository path"),
                    permit: &lease,
                },
                worktree_id(),
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
    assert!(!root.join(run_id().to_hex()).exists());
    assert!(!other_path.exists());
}

#[tokio::test]
async fn same_run_suffix_on_another_lease_path_cannot_create_worktree() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let repository_id = repository.commondir().canonicalize().expect("common dir");
    let wrong_path = scratch.path().join("different").join(run_id().to_hex());
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store
        .insert_agent_run(record(RunState::Queued, repository_id.to_str().expect("UTF-8"), None))
        .await
        .expect("insert run");
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = Arc::new(permit(&repository_id, &wrong_path, FIRST_FENCE));
    let lifecycle = lifecycle(Arc::clone(&store));
    assert!(matches!(
        lifecycle
            .create_worktree(
                run_id(),
                prepared.run.revision,
                RepositoryLeaseScope {
                    repository_path: repository_path.to_str().expect("repository path"),
                    permit: &lease,
                },
                worktree_id(),
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
    assert!(!repository_id.join(git_engine::AGENT_WORKTREE_DIRECTORY).exists());
}

#[tokio::test]
async fn reconciliation_fails_a_vanished_worktree_with_retained_disposition() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let repository_id = repository.commondir().canonicalize().expect("common dir");
    let runs_root = repository_id.join(git_engine::AGENT_WORKTREE_DIRECTORY);
    let repository_id_text = repository_id.to_str().expect("UTF-8 repository path");
    let worktree_path = runs_root.join(run_id().to_hex());
    let worktree_path_text = worktree_path.join(CHECKOUT_DIRECTORY);
    let worktree_path_text = worktree_path_text.to_str().expect("UTF-8 worktree path");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let initial = record(RunState::Queued, repository_id_text, None);
    store.insert_agent_run(initial).await.expect("insert");
    let lifecycle = fenced_lifecycle(Arc::clone(&store));
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let recorded = fixture_transition(
        &store,
        prepared.run.revision,
        RunTransition::WorktreeCreated(identity(repository_id_text, worktree_path_text)),
        NEXT_TIME,
    )
    .await
    .expect("record worktree identity");
    let lease = Arc::new(permit(&repository_id, &worktree_path, NEXT_FENCE));
    let settled = lifecycle
        .reconcile_one(
            recorded,
            RepositoryLeaseScope {
                repository_path: repository_path.to_str().expect("UTF-8 checkout"),
                permit: &lease,
            },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("reconcile");
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.failure, Some(RunFailure::WorktreeChanged));
    assert_eq!(settled.run.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(settled.run.revision, 4);
}

#[tokio::test]
async fn reconciliation_blocks_unknown_liveness_idempotently() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = Arc::new(permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE));
    let blocked = lifecycle
        .reconcile_one(
            prepared,
            RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("blocked");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
    let repeated = lifecycle
        .reconcile_one(
            blocked.clone(),
            RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("idempotent block");
    assert_eq!(repeated.run.revision, blocked.run.revision);
    let failed = lifecycle
        .reconcile_one(
            blocked,
            RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("fenced stopped run");
    assert_eq!(failed.run.state, RunState::RecoveryBlocked);
}

#[tokio::test]
async fn reconciliation_marks_a_stopped_preparing_attempt_as_lost() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let lifecycle = fenced_lifecycle(Arc::clone(&store));
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = Arc::new(permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE));
    let failed = lifecycle
        .reconcile_one(
            prepared,
            RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("reconciled");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(RunFailure::RunnerLost));
}

#[tokio::test]
async fn reconciliation_keeps_terminal_state_when_retirement_fails() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let attempts = Arc::new(AtomicUsize::new(0));
    let lifecycle = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(CompletionRetryRunner { attempts: Arc::clone(&attempts) }),
    );
    let lease = Arc::new(permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE));
    let settled = lifecycle
        .reconcile_one(
            prepared,
            RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("terminal transition persists");
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    let persisted = store.get_agent_run(run_id()).await.expect("persisted terminal run");
    assert_eq!(persisted.run.state, RunState::Failed);
}

#[tokio::test]
async fn reconciliation_retains_proof_when_terminal_transition_conflicts() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let injected = Arc::new(AtomicBool::new(false));
    let retired = Arc::new(AtomicBool::new(false));
    let lifecycle = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(TransitionConflictRunner {
            store: Arc::clone(&store),
            injected: Arc::clone(&injected),
            retired: Arc::clone(&retired),
        }),
    );
    let lease = Arc::new(permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE));
    assert!(matches!(
        lifecycle
            .reconcile_one(
                prepared,
                RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
                ReconcileObservation::LostHandle,
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));
    assert!(!retired.load(Ordering::Acquire));
    let blocked = store.get_agent_run(run_id()).await.expect("retryable run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    let settled = lifecycle
        .reconcile_one(
            blocked,
            RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &lease },
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("retry transition");
    assert_eq!(settled.run.state, RunState::Failed);
    assert!(retired.load(Ordering::Acquire));
}

#[test]
fn limit_retry_persists_session_for_queued_dispatch() {
    let running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    let session_id = CliSessionId::new(CLI_SESSION.to_owned()).expect("session ID");
    let (queued, _) = apply_run_transition(
        &running,
        &RunTransition::RetryAfterLimit { session_id: Some(session_id.clone()) },
        NEXT_TIME,
    )
    .expect("queued retry");
    assert_eq!(queued.run.state, RunState::Queued);
    assert_eq!(queued.resume_session_id, Some(session_id));
}

#[test]
fn limit_retry_at_attempt_cap_returns_typed_failure() {
    let mut running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    running.run.attempt = RunAttempt::new(MAX_LIMIT_ATTEMPTS);
    let result = apply_run_transition(
        &running,
        &RunTransition::RetryAfterLimit { session_id: None },
        NEXT_TIME,
    );
    assert!(matches!(
        result,
        Err(Error::AgentRun {
            reason: AgentRunError::LimitAttemptsExhausted { attempts, .. },
        }) if attempts == MAX_LIMIT_ATTEMPTS
    ));
}

#[test]
fn pause_resume_and_cancel_keep_identity_and_advance_attempts() {
    let running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    let (pausing, _) = apply_run_transition(&running, &RunTransition::PauseRequested, NEXT_TIME)
        .expect("pause intent");
    let (paused, _) =
        apply_run_transition(&pausing, &RunTransition::Paused, NEXT_TIME).expect("paused");
    let resumed = RunTransition::ResumeQueued;
    let (queued, _) = apply_run_transition(&paused, &resumed, NEXT_TIME).expect("resumed");
    assert_eq!(queued.run.run_id, running.run.run_id);
    assert_eq!(queued.run.worktree_id, running.run.worktree_id);
    assert_eq!(queued.run.worktree_path, running.run.worktree_path);
    assert_eq!(queued.run.attempt.value(), running.run.attempt.value() + 1);
    assert!(queued.lease_id.is_none());
    assert!(queued.lease_fence.is_none());
    assert!(queued.owner_instance_id.is_none());
    assert_eq!(queued.run.state, RunState::Queued);
    let (cancelling, _) = apply_run_transition(&queued, &RunTransition::CancelRequested, NEXT_TIME)
        .expect("cancel intent");
    let (cancelled, _) =
        apply_run_transition(&cancelling, &RunTransition::Cancelled, NEXT_TIME).expect("cancelled");
    assert_eq!(cancelled.run.state, RunState::Cancelled);
    assert!(matches!(
        apply_run_transition(&cancelled, &RunTransition::CancelRequested, NEXT_TIME),
        Err(Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } })
    ));
}

#[test]
fn cleanup_requires_a_verified_pending_removal_and_cannot_reopen_removed_identity() {
    let running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    let failure = RunFailure::RunnerExitCode { code: FAILED_RUN_EXIT_CODE };
    let (terminal, exit_step) =
        apply_run_transition(&running, &RunTransition::Failed(failure.clone()), NEXT_TIME)
            .expect("failed guest exit");
    assert_eq!(exit_step.kind, RunStepKind::GuestExit);
    assert_eq!(exit_step.state, RunStepState::Failed);
    assert_eq!(exit_step.failure, Some(failure.clone()));
    assert!(matches!(
        apply_run_transition(
            &terminal,
            &RunTransition::Cleanup(WorktreeDisposition::Removed),
            NEXT_TIME,
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } })
    ));
    let (pending, pending_step) = apply_run_transition(
        &terminal,
        &RunTransition::Cleanup(WorktreeDisposition::CleanRemovable),
        NEXT_TIME,
    )
    .expect("pending removal");
    assert_eq!(pending_step.kind, RunStepKind::WorktreeCleanup);
    assert_eq!(pending_step.state, RunStepState::Succeeded);
    assert_eq!(pending_step.failure, None);
    assert_eq!(pending.run.state, RunState::Failed);
    assert_eq!(pending.run.failure, Some(failure.clone()));
    assert_eq!(pending.ended_at_ms, terminal.ended_at_ms);
    let (removed, removed_step) = apply_run_transition(
        &pending,
        &RunTransition::Cleanup(WorktreeDisposition::Removed),
        NEXT_TIME,
    )
    .expect("removed");
    assert_eq!(removed_step.kind, RunStepKind::WorktreeCleanup);
    assert_eq!(removed_step.state, RunStepState::Succeeded);
    assert_eq!(removed_step.failure, None);
    assert_eq!(removed.run.state, RunState::Failed);
    assert_eq!(removed.run.failure, Some(failure));
    assert_eq!(removed.ended_at_ms, terminal.ended_at_ms);
    assert!(matches!(
        apply_run_transition(
            &removed,
            &RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
            NEXT_TIME,
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } })
    ));
}

#[tokio::test]
async fn completed_author_keeps_a_clean_worktree_for_pull_request_publication() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repo = git2::Repository::init(&repository_path).expect("repository initializes");
    std::fs::write(repository_path.join(INITIAL_FILE), INITIAL_CONTENT).expect("initial file");
    let mut index = repo.index().expect("index opens");
    index.add_path(Path::new(INITIAL_FILE)).expect("file stages");
    index.write().expect("index writes");
    let tree = repo.find_tree(index.write_tree().expect("tree writes")).expect("tree opens");
    let signature = git2::Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, INITIAL_COMMIT_MESSAGE, &tree, &[])
        .expect("initial commit");
    let repository_id = repo.commondir().canonicalize().expect("common directory");
    let repository_text = repository_path.to_str().expect("repository path");
    let worktree = git_engine::create_agent_worktree(repository_text, run_id(), worktree_id())
        .expect("agent worktree opens");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    insert_completed_author_run(
        &store,
        run_id(),
        worktree.clone(),
        FIRST_TIME,
        WorktreeDisposition::Active,
    )
    .await;
    let lease = Arc::new(permit(
        &repository_id,
        worktree.canonical_path.parent().expect("run directory"),
        FIRST_FENCE,
    ));
    let revision = store.get_agent_run(run_id()).await.expect("completed run").run.revision;
    let cleaned = fenced_lifecycle(store)
        .cleanup(
            run_id(),
            revision,
            RepositoryLeaseScope { repository_path: repository_text, permit: &lease },
            RunnerStopReport::fenced_for_test(run_id(), RunAttempt::new(1)),
            NEXT_TIME,
        )
        .await
        .expect("cleanup succeeds");
    assert_eq!(cleaned.run.disposition, WorktreeDisposition::CleanRemovable);
    assert!(worktree.canonical_path.exists());
    retained_author_cleanup(false).await;
    retained_author_cleanup(true).await;
}

async fn retained_author_cleanup(dirty_oldest: bool) {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repo = git2::Repository::init(&repository_path).expect("repository initializes");
    std::fs::write(repository_path.join(INITIAL_FILE), INITIAL_CONTENT).expect("initial file");
    let mut index = repo.index().expect("index opens");
    index.add_path(Path::new(INITIAL_FILE)).expect("file stages");
    index.write().expect("index writes");
    let tree = repo.find_tree(index.write_tree().expect("tree writes")).expect("tree opens");
    let signature = git2::Signature::now(AUTHOR_NAME, AUTHOR_EMAIL).expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, INITIAL_COMMIT_MESSAGE, &tree, &[])
        .expect("initial commit");
    let repository_id = repo.commondir().canonicalize().expect("common directory");
    let repository_text = repository_path.to_str().expect("repository path");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let population = RETAINED_AUTHOR_WORKTREE_LIMIT + 1;
    let mut worktrees = Vec::new();
    for ordinal in 1..=population {
        let run_id = AgentRunId::from_bytes([ordinal as u8; 16]);
        let worktree_id = WorktreeId::from_bytes([(ordinal + population) as u8; 16]);
        let worktree = git_engine::create_agent_worktree(repository_text, run_id, worktree_id)
            .expect("agent worktree opens");
        let disposition = if ordinal == population {
            WorktreeDisposition::Active
        } else {
            WorktreeDisposition::CleanRemovable
        };
        insert_completed_author_run(
            &store,
            run_id,
            worktree.clone(),
            FIRST_TIME + ordinal as i64,
            disposition,
        )
        .await;
        worktrees.push(worktree.canonical_path);
    }
    assert_eq!(worktrees.len(), population);
    if dirty_oldest {
        std::fs::write(worktrees[0].join("uncommitted.txt"), INITIAL_CONTENT)
            .expect("oldest worktree dirtied");
    }
    let latest = AgentRunId::from_bytes([population as u8; 16]);
    let lease = Arc::new(permit(
        &repository_id,
        worktrees[population - 1].parent().expect("run directory"),
        FIRST_FENCE,
    ));
    let revision = store.get_agent_run(latest).await.expect("completed run").run.revision;
    let cleaned = fenced_lifecycle(Arc::clone(&store))
        .cleanup(
            latest,
            revision,
            RepositoryLeaseScope { repository_path: repository_text, permit: &lease },
            RunnerStopReport::fenced_for_test(latest, RunAttempt::new(1)),
            NEXT_TIME + population as i64,
        )
        .await
        .expect("cleanup succeeds");
    assert_eq!(cleaned.run.disposition, WorktreeDisposition::CleanRemovable);
    let oldest = store.get_agent_run(AgentRunId::from_bytes([1; 16])).await.expect("oldest run");
    if dirty_oldest {
        assert_eq!(oldest.run.disposition, WorktreeDisposition::RetainedDirty);
        assert!(worktrees[0].exists());
    } else {
        assert_eq!(oldest.run.disposition, WorktreeDisposition::Removed);
        assert!(!worktrees[0].exists());
    }
    for path in worktrees.iter().skip(1) {
        assert!(path.exists());
    }
}

#[tokio::test]
async fn orphan_recovery_refuses_an_unmatched_worktree() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let repository_id = repository.commondir().canonicalize().expect("common dir");
    let runs_root = repository_id.join(git_engine::AGENT_WORKTREE_DIRECTORY);
    std::fs::create_dir(&runs_root).expect("agent root");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store
        .insert_agent_run(record(RunState::Queued, repository_id.to_str().expect("UTF-8"), None))
        .await
        .expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = Arc::new(permit(&repository_id, &runs_root.join(run_id().to_hex()), NEXT_FENCE));
    assert!(matches!(
        lifecycle
            .recover_orphan(
                run_id(),
                prepared.run.revision,
                RepositoryLeaseScope {
                    repository_path: repository_path.to_str().expect("UTF-8 checkout"),
                    permit: &lease,
                },
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } })
    ));
    let retained = store.get_agent_run(run_id()).await.expect("unchanged row");
    assert_eq!(retained.run.revision, prepared.run.revision);
}

#[test]
fn recovered_worktree_replaces_the_old_attempt_fence() {
    let current = record(RunState::Preparing, REPOSITORY_ID, None);
    let recovered = RunTransition::WorktreeRecovered {
        identity: identity(REPOSITORY_ID, WORKTREE_CHECKOUT_PATH),
        lease_id: LEASE_ID.to_owned(),
        fence: RepositoryLeaseFence::new(NEXT_FENCE).expect("fence"),
        owner_instance_id: OWNER.to_owned(),
    };
    let (next, step) = apply_run_transition(&current, &recovered, NEXT_TIME).expect("recovery");
    assert_eq!(next.lease_fence, Some(NEXT_FENCE));
    assert_eq!(next.run.worktree_id, Some(worktree_id()));
    assert_eq!(step.kind, shared_types::agent_runtime::RunStepKind::WorktreeCreate);
    let stale = RunTransition::WorktreeRecovered {
        identity: identity(REPOSITORY_ID, WORKTREE_CHECKOUT_PATH),
        lease_id: LEASE_ID.to_owned(),
        fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
        owner_instance_id: OWNER.to_owned(),
    };
    assert!(matches!(
        apply_run_transition(&current, &stale, NEXT_TIME),
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
}

#[tokio::test]
async fn reconciliation_records_a_missing_repository_as_typed_failure() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let report = lifecycle
        .reconcile::<TestPermit, _>(|_| Ok(None), NEXT_TIME)
        .await
        .expect("reconciliation");
    assert_eq!(report.examined, 1);
    assert_eq!(report.settled, 1);
    let failed = store.get_agent_run(run_id()).await.expect("failed row");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(RunFailure::WorktreeChanged));
}

#[tokio::test]
async fn reconciliation_retains_an_unproven_attempt_when_repository_vanishes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared =
        fixture_transition(&store, 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    fixture_transition(
        &store,
        prepared.run.revision,
        RunTransition::WorktreeCreated(identity(REPOSITORY_ID, WORKTREE_CHECKOUT_PATH)),
        NEXT_TIME,
    )
    .await
    .expect("worktree identity");
    let first = lifecycle
        .reconcile::<TestPermit, _>(|_| Ok(None), NEXT_TIME)
        .await
        .expect("first reconciliation");
    assert_eq!(first.examined, 1);
    assert_eq!(first.blocked, 1);
    assert_eq!(first.settled, 1);
    let retained = store.get_agent_run(run_id()).await.expect("retained row");
    assert_eq!(retained.run.state, RunState::RecoveryBlocked);
    assert_eq!(retained.run.failure, Some(RunFailure::WorktreeChanged));
    assert_eq!(retained.run.disposition, WorktreeDisposition::RetainedUnknown);
    let repeated = lifecycle
        .reconcile::<TestPermit, _>(|_| Ok(None), NEXT_TIME)
        .await
        .expect("repeat reconciliation");
    assert_eq!(repeated.examined, 1);
    assert_eq!(repeated.settled, 0);
}

#[tokio::test]
async fn reconciliation_rejects_a_stale_row_and_live_owner_grant() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let initial = record(RunState::Queued, REPOSITORY_ID, None);
    store.insert_agent_run(initial.clone()).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared = fixture_transition(&store, initial.run.revision, events().remove(0), NEXT_TIME)
        .await
        .expect("prepare");
    let matching =
        Arc::new(permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), FIRST_FENCE));
    assert!(matches!(
        lifecycle
            .reconcile_one(
                initial,
                RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &matching },
                ReconcileObservation::LiveOwner,
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));
    let stale = Arc::new(permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE));
    assert!(matches!(
        lifecycle
            .reconcile_one(
                prepared,
                RepositoryLeaseScope { repository_path: REPOSITORY_ID, permit: &stale },
                ReconcileObservation::LiveOwner,
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
}

#[tokio::test]
async fn cancelled_grant_refuses_cancel_before_persisting_intent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let initial = record(RunState::Queued, REPOSITORY_ID, None);
    store.insert_agent_run(initial.clone()).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let stale = permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), FIRST_FENCE);
    let stale = TestPermit(stale.0, false);
    assert!(matches!(
        lifecycle.cancel(run_id(), initial.run.revision, &stale, None, NEXT_TIME).await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
    let retained = store.get_agent_run(run_id()).await.expect("unchanged row");
    assert_eq!(retained.run.state, RunState::Queued);
    assert_eq!(retained.run.revision, initial.run.revision);
}

#[tokio::test]
async fn prepare_requires_a_live_publication_before_cas() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store.insert_agent_run(record(RunState::Queued, REPOSITORY_ID, None)).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let granted = permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), FIRST_FENCE);
    let stale = TestPermit(granted.0.clone(), false);
    assert!(matches!(
        lifecycle.prepare(run_id(), 0, &stale, NEXT_TIME, WORKER_CAPACITY, OUTPUT_CAPACITY).await,
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } })
    ));
    let prepared = lifecycle
        .prepare(run_id(), 0, &granted, NEXT_TIME, WORKER_CAPACITY, OUTPUT_CAPACITY)
        .await
        .expect("prepare");
    assert_eq!(prepared.run.state, RunState::Preparing);
    assert_eq!(prepared.lease_fence, Some(FIRST_FENCE));
    assert_eq!(prepared.run.attempt.value(), 1);
}

#[test]
fn cli_exit_failure_records_guest_exit_before_recovery_finishes() {
    let mut running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    running.run.required_isolation = IsolationClass::MicroVm;
    running.run.actual_isolation = Some(IsolationClass::MicroVm);
    let failure = RunFailure::AgentCliExited {
        code: CLI_FAILURE_EXIT_CODE,
        diagnostic: None,
        stderr_tail: None,
        relay_reason: None,
    };
    let (direct, direct_step) =
        apply_run_transition(&running, &RunTransition::Failed(failure.clone()), NEXT_TIME)
            .expect("direct guest failure");
    assert_eq!(direct.run.state, RunState::Failed);
    assert_eq!(direct.run.failure, Some(failure.clone()));
    assert_eq!(direct_step.kind, RunStepKind::GuestExit);
    assert_eq!(direct_step.failure, Some(failure.clone()));
    let (blocked, exit_step) =
        apply_run_transition(&running, &RunTransition::RecoveryBlocked(failure.clone()), NEXT_TIME)
            .expect("guest exit pending recovery");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(failure.clone()));
    assert_eq!(exit_step.kind, RunStepKind::GuestExit);
    assert_eq!(exit_step.failure, Some(failure.clone()));
    assert_eq!(blocked.lease_fence, running.lease_fence);
    assert_eq!(blocked.ended_at_ms, None);
    let (failed, recovery_step) =
        apply_run_transition(&blocked, &RunTransition::Failed(failure.clone()), NEXT_TIME)
            .expect("confirmed recovery");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(failure.clone()));
    assert_eq!(recovery_step.kind, RunStepKind::Reconcile);
    assert_eq!(recovery_step.failure, Some(failure));
    assert!(recovery_step.sequence > exit_step.sequence);
    assert_eq!(failed.ended_at_ms, Some(NEXT_TIME));
}

#[test]
fn first_host_rejection_survives_recovery_and_cleanup_failures() {
    let running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_CHECKOUT_PATH));
    let failure = RunFailure::RunnerHostRejected {
        cause: Box::new(
            HostFailureCause::new(
                HostOperation::Scan,
                MicroVmStage::ShareRevalidation,
                HostPredicate::SingleLink,
            )
            .at_path(INITIAL_FILE.as_bytes()),
        ),
    };
    let (rejected, first_step) =
        apply_run_transition(&running, &RunTransition::RecoveryBlocked(failure.clone()), NEXT_TIME)
            .expect("first host rejection");
    assert_eq!(rejected.run.failure, Some(failure.clone()));
    assert_eq!(first_step.kind, RunStepKind::Reconcile);
    assert_eq!(first_step.failure, Some(failure.clone()));
    let (blocked, cleanup_step) = apply_run_transition(
        &rejected,
        &RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
        NEXT_TIME,
    )
    .expect("cleanup stop failure");
    assert_eq!(blocked.run.failure, Some(failure.clone()));
    assert_eq!(cleanup_step.kind, RunStepKind::Reconcile);
    assert_eq!(cleanup_step.failure, Some(RunFailure::StopUnconfirmed));
    let (failed, failed_step) = apply_run_transition(
        &blocked,
        &RunTransition::Failed(RunFailure::WorktreeChanged),
        NEXT_TIME,
    )
    .expect("cleanup worktree failure");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(failure.clone()));
    assert_eq!(failed_step.kind, RunStepKind::Reconcile);
    assert_eq!(failed_step.failure, Some(RunFailure::WorktreeChanged));
    let (cleaned, cleanup) = apply_run_transition(
        &failed,
        &RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
        NEXT_TIME,
    )
    .expect("retain failed worktree");
    assert_eq!(cleaned.run.failure, Some(failure.clone()));
    assert_eq!(cleanup.kind, RunStepKind::WorktreeCleanup);
    assert_eq!(cleanup.state, RunStepState::Succeeded);
    assert_eq!(cleanup.failure, None);
    assert!(matches!(
        RunTransition::confirmed_cancellation(&blocked.run),
        RunTransition::Failed(recorded) if recorded == failure
    ));
}
