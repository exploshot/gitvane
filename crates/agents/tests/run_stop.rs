use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, LeaseError, LeaseId, LeaseService,
    MicroVmBackendHandle, PublicationPermit, ReconcileObservation, RepositoryLeaseControlRecord,
    RepositoryLeaseFence, RepositoryLeaseGrant, RepositoryLeaseHolder, RepositoryLeasePermit,
    RepositoryLeaseScope, RepositoryLeaseStatus, RunContext, RunHandle, RunLifecycle,
    RunTransition, RunnerExitEvidence, RunnerLiveness, RunnerStopReport, RunnerStopVerdict,
    SystemLeaseClock, apply_run_transition,
};
use git_engine::AgentWorktreeIdentity;
use shared_errors::{AgentRunError, Error, MicroVmRefusal};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunFailure, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::microvm::{
    GuestExit, MicroVmSessionId, ResidueKind, TeardownReport, TeardownResidue,
};
use shared_types::remote_workers::WorkerOutcome;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use store::{AgentRunRecord, SqlStore, open_app_sql_store, open_peer_sql_store};
use tokio::sync::watch;

const FIRST_TIME: i64 = 100;
const NEXT_TIME: i64 = 101;
const FIRST_FENCE: u64 = 1;
const NEXT_FENCE: u64 = 2;
const FAILURE_EXIT_CODE: i32 = 1;
const PROCESS_FAILURE_EXIT_CODE: u8 = 1;
const GUEST_KILL_SIGNAL: i32 = 9;
const SUCCESS_EXIT_CODE: i32 = 0;
const OTHER_RUN_ID_BYTES: [u8; 16] = [3; 16];
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const REPOSITORY: &str = "/repository/common";
const WORKTREE_RUN: &str = "/repository/runs/00000000000000000000000000000001";
const WORKTREE: &str = "/repository/runs/00000000000000000000000000000001/checkout";
const OWNER: &str = "agent";
const TASK: &str = "task";

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([1; 16])
}

fn worktree_id() -> WorktreeId {
    WorktreeId::from_bytes([2; 16])
}

#[test]
fn runner_stop_proof_requires_matching_attempt_and_advanced_fence() {
    let attempt = RunAttempt::new(FIRST_FENCE);
    let old_fence = RepositoryLeaseFence::new(FIRST_FENCE).expect("old fence");
    let new_fence = RepositoryLeaseFence::new(NEXT_FENCE).expect("new fence");
    let proof = agents::RunnerStopProof::observed_exit_for_test(run_id(), attempt, old_fence);
    assert!(proof.confirms_fenced_attempt(run_id(), attempt, old_fence, new_fence));
    assert!(!proof.confirms_fenced_attempt(run_id(), attempt, old_fence, old_fence));
    assert!(!proof.matches_attempt(run_id(), RunAttempt::new(NEXT_FENCE), old_fence));
    assert!(!proof.matches_attempt(AgentRunId::from_bytes(OTHER_RUN_ID_BYTES), attempt, old_fence));
}

fn queued() -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: run_id(),
            run_group_id: RunGroupId::new("group".to_owned()).expect("group"),
            repository_id: REPOSITORY.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: FIRST_TIME,
            updated_at_ms: FIRST_TIME,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: TASK.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

async fn prepared(store: &SqlStore, with_worktree: bool) -> AgentRunRecord {
    let initial = queued();
    store.insert_agent_run(initial.clone()).await.expect("insert");
    let transition = RunTransition::Prepare {
        lease_id: LEASE_ID.to_owned(),
        fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
        owner_instance_id: OWNER.to_owned(),
    };
    let (next, step) = apply_run_transition(&initial, &transition, NEXT_TIME).expect("prepare");
    store
        .transition_agent_run(run_id(), initial.run.revision, next.clone(), step)
        .await
        .expect("persist prepare");
    if !with_worktree {
        return next;
    }
    let identity = AgentWorktreeIdentity {
        repository_id: REPOSITORY.to_owned(),
        worktree_id: worktree_id(),
        canonical_path: PathBuf::from(WORKTREE),
        admin_identity: format!("gitvane-agent-{}-{}", run_id(), worktree_id()),
    };
    let (recorded, step) =
        apply_run_transition(&next, &RunTransition::WorktreeCreated(identity), NEXT_TIME)
            .expect("record worktree");
    store
        .transition_agent_run(run_id(), next.run.revision, recorded.clone(), step)
        .await
        .expect("persist worktree");
    recorded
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

struct TestPermit(RepositoryLeaseGrant);

impl RepositoryLeasePermit for TestPermit {
    type Publication<'permit>
        = TestPublication
    where
        Self: 'permit;

    fn grant(&self) -> &RepositoryLeaseGrant {
        &self.0
    }

    fn enter_publication(&self) -> Result<Self::Publication<'_>, LeaseError> {
        Ok(TestPublication)
    }

    fn release(self) -> Result<(), LeaseError> {
        Ok(())
    }
}

fn permit() -> Arc<TestPermit> {
    permit_with_fence(NEXT_FENCE)
}

fn permit_with_fence(fence: u64) -> Arc<TestPermit> {
    let holder = RepositoryLeaseHolder::new(
        LeaseId::from_hex(LEASE_ID).expect("lease ID"),
        OWNER.to_owned(),
        TASK.to_owned(),
    )
    .expect("holder");
    let record = RepositoryLeaseControlRecord::new(
        holder,
        PathBuf::from(WORKTREE_RUN),
        RepositoryLeaseFence::new(fence).expect("fence"),
        RepositoryLeaseStatus::Active,
    )
    .expect("record");
    Arc::new(TestPermit(
        RepositoryLeaseGrant::new(PathBuf::from(REPOSITORY), record).expect("grant"),
    ))
}

struct ProviderRunner {
    verdict: RunnerStopVerdict,
    loses_recovery_handle: bool,
}

impl AgentRunner for ProviderRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::DirectProcess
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
        fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        let verdict = self.verdict.clone();
        let loses_recovery_handle = self.loses_recovery_handle;
        Box::pin(async move {
            if loses_recovery_handle {
                return Err(Error::AgentRun {
                    reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() },
                });
            }
            Ok(matches!(verdict, RunnerStopVerdict::Fenced)
                .then(|| agents::RunnerStopProof::observed_exit_for_test(run_id, attempt, fence)))
        })
    }
}

fn scope(permit: &Arc<TestPermit>) -> RepositoryLeaseScope<'_, TestPermit> {
    RepositoryLeaseScope { repository_path: REPOSITORY, permit }
}

#[tokio::test]
async fn lost_process_handle_without_exit_evidence_stays_blocked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, false).await;
    let leases =
        Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).expect("leases"));
    let lifecycle = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(DirectProcessRunner::new(leases, Arc::clone(&store))),
    );
    let grant = permit();
    let blocked = lifecycle
        .reconcile_one(current, scope(&grant), ReconcileObservation::LostHandle, NEXT_TIME)
        .await
        .expect("reconcile");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
    assert_eq!(blocked.ended_at_ms, None);
}

#[tokio::test]
async fn fresh_direct_runner_reconciles_a_durable_exit_proof() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, false).await;
    store
        .record_agent_run_process_exit(run_id(), current.run.attempt, FIRST_FENCE)
        .await
        .expect("persist exit observation");
    drop(store);
    let reopened = Arc::new(open_peer_sql_store(scratch.path()).expect("reopened store"));
    let leases =
        Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock::default())).expect("leases"));
    let lifecycle = RunLifecycle::new(
        Arc::clone(&reopened),
        Arc::new(DirectProcessRunner::new(leases, Arc::clone(&reopened))),
    );
    let grant = permit();
    let settled = lifecycle
        .reconcile_one(current, scope(&grant), ReconcileObservation::LostHandle, NEXT_TIME)
        .await
        .expect("reconcile observed exit");
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(settled.ended_at_ms, Some(NEXT_TIME));
}

#[tokio::test]
async fn lost_provider_handle_settles_only_after_provider_fence() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, false).await;
    let lifecycle = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(ProviderRunner {
            verdict: RunnerStopVerdict::Fenced,
            loses_recovery_handle: false,
        }),
    );
    let grant = permit();
    let settled = lifecycle
        .reconcile_one(current, scope(&grant), ReconcileObservation::LostHandle, NEXT_TIME)
        .await
        .expect("reconcile");
    assert_eq!(settled.run.state, RunState::Failed);
    assert_eq!(settled.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(settled.ended_at_ms, Some(NEXT_TIME));
}

#[tokio::test]
async fn unknown_liveness_never_settles_or_releases_worktree() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, true).await;
    let lifecycle = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(ProviderRunner {
            verdict: RunnerStopVerdict::Unknown,
            loses_recovery_handle: false,
        }),
    );
    let grant = permit();
    let blocked = lifecycle
        .reconcile_one(current, scope(&grant), ReconcileObservation::LostHandle, NEXT_TIME)
        .await
        .expect("reconcile");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
    assert_eq!(blocked.run.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(blocked.run.worktree_id, Some(worktree_id()));
    assert_eq!(blocked.ended_at_ms, None);
    let repeated = lifecycle
        .reconcile_one(blocked.clone(), scope(&grant), ReconcileObservation::LostHandle, NEXT_TIME)
        .await
        .expect("repeat reconcile");
    assert_eq!(repeated.run.revision, blocked.run.revision);
    assert_eq!(repeated.run.worktree_path.as_deref(), Some(WORKTREE));
}

#[tokio::test]
async fn lost_provider_recovery_handle_blocks_without_aborting_reconciliation() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, true).await;
    let lifecycle = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(ProviderRunner {
            verdict: RunnerStopVerdict::Fenced,
            loses_recovery_handle: true,
        }),
    );
    let grant = permit();
    let report = lifecycle
        .reconcile::<TestPermit, _>(
            |_| {
                Ok(Some((
                    REPOSITORY.to_owned(),
                    Arc::clone(&grant),
                    ReconcileObservation::LostHandle,
                )))
            },
            NEXT_TIME,
        )
        .await
        .expect("reconcile");
    assert_eq!(report.examined, 1);
    assert_eq!(report.blocked, 1);
    let blocked = store.get_agent_run(current.run.run_id).await.expect("blocked run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
    assert_eq!(blocked.run.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(blocked.run.worktree_id, Some(worktree_id()));
    assert_eq!(blocked.ended_at_ms, None);
}

struct FakeMicroVmBackend {
    isolation: IsolationClass,
    status: watch::Sender<RunnerLiveness>,
    teardown: TeardownReport,
    fence_on_stop: bool,
}

impl MicroVmBackendHandle for FakeMicroVmBackend {
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        Box::pin(async { Ok(true) })
    }

    fn session_id(&self) -> MicroVmSessionId {
        MicroVmSessionId::try_from(run_id().to_hex()).expect("session ID")
    }

    fn isolation(&self) -> IsolationClass {
        self.isolation
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.subscribe()
    }

    fn take_events(
        &self,
    ) -> shared_errors::Result<tokio::sync::mpsc::Receiver<shared_types::microvm::SessionEvent>>
    {
        let (_sender, receiver) = tokio::sync::mpsc::channel(1);
        Ok(receiver)
    }

    fn cancel(&self) {}

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let report = self.teardown.clone();
        let status = self.status.clone();
        let fence_on_stop = self.fence_on_stop;
        Box::pin(async move {
            if fence_on_stop {
                status.send_replace(RunnerLiveness::Fenced);
            }
            Ok(report)
        })
    }
}

fn fake_micro_vm(
    isolation: IsolationClass,
    teardown: TeardownReport,
) -> (Box<dyn MicroVmBackendHandle>, watch::Sender<RunnerLiveness>) {
    let (status, _) = watch::channel(RunnerLiveness::Alive);
    (
        Box::new(FakeMicroVmBackend {
            isolation,
            status: status.clone(),
            teardown,
            fence_on_stop: false,
        }),
        status,
    )
}

fn teardown(residue: Vec<TeardownResidue>) -> TeardownReport {
    TeardownReport {
        session_id: MicroVmSessionId::try_from(run_id().to_hex()).expect("session ID"),
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue,
    }
}

struct FakeMicroVmRunner;

impl AgentRunner for FakeMicroVmRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        Box::pin(async move {
            Err(Error::AgentRun {
                reason: AgentRunError::RunnerLost { run_id: context.run_id.to_hex() },
            })
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        _run_id: AgentRunId,
        _attempt: RunAttempt,
        _fence: agents::RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<agents::RunnerStopProof>> {
        Box::pin(async { Ok(None) })
    }
}

#[tokio::test]
async fn one_vm_exit_wakes_two_waiters_and_late_waiter() {
    let (backend, status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let handle = RunHandle::micro_vm(run_id(), RunAttempt::new(0), backend).expect("handle");
    let first = tokio::spawn(handle.terminal_waiter());
    let second = tokio::spawn(handle.terminal_waiter());
    tokio::task::yield_now().await;
    let exit =
        RunnerLiveness::Exited(agents::RunnerExitEvidence::MicroVm(GuestExit::Code { code: 0 }));
    status.send_replace(exit);
    let (first_result, second_result) = tokio::join!(first, second);
    first_result.expect("first join").expect("first waiter");
    second_result.expect("second join").expect("second waiter");
    tokio::time::timeout(Duration::ZERO, handle.terminal_waiter())
        .await
        .expect("late waiter ready")
        .expect("late waiter succeeded");
}

async fn settle_vm_exit_failure(outcome: GuestExit) -> RunFailure {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let mut current = queued();
    current.run.state = RunState::Running;
    current.run.required_isolation = IsolationClass::MicroVm;
    current.run.actual_isolation = Some(IsolationClass::MicroVm);
    current.run.attempt = RunAttempt::new(FIRST_FENCE);
    current.lease_id = Some(LEASE_ID.to_owned());
    current.lease_fence = Some(FIRST_FENCE);
    current.owner_instance_id = Some(OWNER.to_owned());
    store.insert_agent_run(current.clone()).await.expect("insert running run");
    let (backend, status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let handle = RunHandle::micro_vm(run_id(), current.run.attempt, backend).expect("handle");
    status.send_replace(RunnerLiveness::Exited(agents::RunnerExitEvidence::MicroVm(outcome)));
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let settled = lifecycle
        .settle(run_id(), current.run.revision, grant.as_ref(), &handle, NEXT_TIME)
        .await
        .expect("settled run");
    assert_eq!(settled.run.state, RunState::Failed);
    settled.run.failure.expect("typed run failure")
}

#[tokio::test]
async fn socket_stalled_vm_exit_persists_typed_run_failure() {
    assert_eq!(
        settle_vm_exit_failure(GuestExit::Refused { reason: MicroVmRefusal::EgressSocketStalled })
            .await,
        RunFailure::EgressSocketStalled
    );
    assert_eq!(
        settle_vm_exit_failure(GuestExit::Code { code: FAILURE_EXIT_CODE }).await,
        RunFailure::RunnerExitCode { code: FAILURE_EXIT_CODE }
    );
}

#[tokio::test]
async fn failed_guest_cli_exit_settles_as_runner_failed_not_lost() {
    let cases = [
        (
            GuestExit::Code { code: FAILURE_EXIT_CODE },
            RunFailure::RunnerExitCode { code: FAILURE_EXIT_CODE },
        ),
        (GuestExit::Signal { signal: GUEST_KILL_SIGNAL }, RunFailure::RunnerFailed),
        (
            GuestExit::Refused { reason: MicroVmRefusal::GuestTaskLaunchFailed },
            RunFailure::RunnerFailed,
        ),
        (GuestExit::Lost, RunFailure::RunnerLost),
    ];
    let mut observed = 0;
    for (outcome, expected) in cases {
        assert_eq!(settle_vm_exit_failure(outcome.clone()).await, expected, "{outcome:?}");
        observed += 1;
    }
    assert!(observed > 0);
}

#[test]
fn exit_evidence_names_the_failing_runner_stage() {
    let cases = [
        (
            RunnerExitEvidence::MicroVm(GuestExit::Code { code: FAILURE_EXIT_CODE }),
            RunFailure::RunnerExitCode { code: FAILURE_EXIT_CODE },
        ),
        (
            RunnerExitEvidence::MicroVm(GuestExit::Signal { signal: GUEST_KILL_SIGNAL }),
            RunFailure::RunnerFailed,
        ),
        (
            RunnerExitEvidence::MicroVm(GuestExit::Refused {
                reason: MicroVmRefusal::GuestTaskLaunchFailed,
            }),
            RunFailure::RunnerFailed,
        ),
        (
            RunnerExitEvidence::MicroVm(GuestExit::Refused {
                reason: MicroVmRefusal::EgressSocketStalled,
            }),
            RunFailure::EgressSocketStalled,
        ),
        (
            RunnerExitEvidence::MicroVm(GuestExit::SubscriptionRefreshFailed),
            RunFailure::SubscriptionRefreshFailed,
        ),
        (RunnerExitEvidence::MicroVm(GuestExit::Lost), RunFailure::RunnerLost),
        (
            RunnerExitEvidence::Process(WorkerOutcome::Exited { code: PROCESS_FAILURE_EXIT_CODE }),
            RunFailure::RunnerLost,
        ),
    ];
    let mut observed = 0;
    for (evidence, expected) in cases {
        assert_eq!(evidence.run_failure(), expected, "{evidence:?}");
        observed += 1;
    }
    assert!(observed > 0);
}

#[tokio::test]
async fn subscription_refresh_vm_exit_persists_typed_run_failure() {
    assert_eq!(
        settle_vm_exit_failure(GuestExit::SubscriptionRefreshFailed).await,
        RunFailure::SubscriptionRefreshFailed
    );
}

#[tokio::test]
async fn pre_stopped_vm_preserves_successful_exit_through_settlement() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let mut current = queued();
    current.run.state = RunState::Running;
    current.run.required_isolation = IsolationClass::MicroVm;
    current.run.actual_isolation = Some(IsolationClass::MicroVm);
    current.run.attempt = RunAttempt::new(FIRST_FENCE);
    current.lease_id = Some(LEASE_ID.to_owned());
    current.lease_fence = Some(FIRST_FENCE);
    current.owner_instance_id = Some(OWNER.to_owned());
    store.insert_agent_run(current.clone()).await.expect("insert running run");
    let (status, _) = watch::channel(RunnerLiveness::Alive);
    let exit = agents::RunnerExitEvidence::MicroVm(GuestExit::Code { code: SUCCESS_EXIT_CODE });
    status.send_replace(RunnerLiveness::Exited(exit.clone()));
    let backend = Box::new(FakeMicroVmBackend {
        isolation: IsolationClass::MicroVm,
        status: status.clone(),
        teardown: teardown(Vec::new()),
        fence_on_stop: true,
    });
    let handle = RunHandle::micro_vm(run_id(), current.run.attempt, backend).expect("handle");
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let report = lifecycle
        .stop(run_id(), current.run.revision, grant.as_ref(), &handle)
        .await
        .expect("stop report");
    assert!(report.confirmed());
    assert_eq!(report.verdict(), RunnerStopVerdict::Exited(exit));
    assert_eq!(*status.borrow(), RunnerLiveness::Fenced);
    let settled = lifecycle
        .settle(run_id(), current.run.revision, grant.as_ref(), &handle, NEXT_TIME)
        .await
        .expect("settled run");
    assert_eq!(settled.run.state, RunState::Completed);
}

#[tokio::test]
async fn dropping_vm_handle_without_exit_does_not_resolve_waiter() {
    let (backend, status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let handle = RunHandle::micro_vm(run_id(), RunAttempt::new(0), backend).expect("handle");
    let waiter = handle.terminal_waiter();
    drop(handle);
    assert!(tokio::time::timeout(Duration::from_millis(20), waiter).await.is_err());
    assert_eq!(*status.borrow(), RunnerLiveness::Alive);
}

#[tokio::test]
async fn vm_teardown_residue_blocks_cancellation() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, true).await;
    let residue = TeardownResidue { kind: ResidueKind::Mount, identifier: WORKTREE.to_owned() };
    let (backend, _status) =
        fake_micro_vm(IsolationClass::MicroVm, teardown(vec![residue.clone()]));
    let handle = RunHandle::micro_vm(run_id(), current.run.attempt, backend).expect("handle");
    let report = handle.stop_micro_vm().await.expect("stop report");
    assert_eq!(report.verdict(), RunnerStopVerdict::NotConfirmed);
    assert_eq!(report.residue().len(), 1);
    assert_eq!(report.residue(), &[residue]);
    assert!(!report.confirmed());
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let blocked = lifecycle
        .cancel(run_id(), current.run.revision, grant.as_ref(), Some(&handle), NEXT_TIME)
        .await
        .expect("blocked run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
}

#[tokio::test]
async fn vm_stop_requires_complete_teardown_proof() {
    let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let clean = RunHandle::micro_vm(run_id(), RunAttempt::new(0), backend).expect("clean handle");
    let clean_report = clean.stop_micro_vm().await.expect("clean report");
    assert!(clean_report.confirmed());
    assert_eq!(clean_report.verdict(), RunnerStopVerdict::Fenced);

    let mut incomplete = teardown(Vec::new());
    incomplete.mounts_released = false;
    let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, incomplete);
    let handle = RunHandle::micro_vm(run_id(), RunAttempt::new(0), backend).expect("handle");
    let report = handle.stop_micro_vm().await.expect("incomplete report");
    assert!(!report.confirmed());
    assert_eq!(report.verdict(), RunnerStopVerdict::NotConfirmed);
}

#[tokio::test]
async fn wrong_vm_teardown_session_keeps_cancellation_blocked() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let current = prepared(&store, true).await;
    let mut wrong = teardown(Vec::new());
    wrong.session_id = MicroVmSessionId::try_from(AgentRunId::from_bytes([3; 16]).to_hex())
        .expect("other session ID");
    let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, wrong);
    let handle = RunHandle::micro_vm(run_id(), current.run.attempt, backend).expect("handle");
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let blocked = lifecycle
        .cancel(run_id(), current.run.revision, grant.as_ref(), Some(&handle), NEXT_TIME)
        .await
        .expect("blocked run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
}

async fn running_micro_vm(store: &SqlStore) -> AgentRunRecord {
    let mut initial = queued();
    initial.run.required_isolation = IsolationClass::MicroVm;
    store.insert_agent_run(initial.clone()).await.expect("insert");
    let prepare = RunTransition::Prepare {
        lease_id: LEASE_ID.to_owned(),
        fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
        owner_instance_id: OWNER.to_owned(),
    };
    let (prepared, step) = apply_run_transition(&initial, &prepare, NEXT_TIME).expect("prepare");
    store
        .transition_agent_run(run_id(), initial.run.revision, prepared.clone(), step)
        .await
        .expect("persist prepare");
    let identity = AgentWorktreeIdentity {
        repository_id: REPOSITORY.to_owned(),
        worktree_id: worktree_id(),
        canonical_path: PathBuf::from(WORKTREE),
        admin_identity: format!("gitvane-agent-{}-{}", run_id(), worktree_id()),
    };
    let (worktree, step) =
        apply_run_transition(&prepared, &RunTransition::WorktreeCreated(identity), NEXT_TIME)
            .expect("worktree");
    store
        .transition_agent_run(run_id(), prepared.run.revision, worktree.clone(), step)
        .await
        .expect("persist worktree");
    let (running, step) = apply_run_transition(
        &worktree,
        &RunTransition::Started(IsolationClass::MicroVm),
        NEXT_TIME,
    )
    .expect("start");
    store
        .transition_agent_run(run_id(), worktree.run.revision, running.clone(), step)
        .await
        .expect("persist running");
    running
}

async fn blocked_runner_failure(store: &SqlStore, failure: RunFailure) -> AgentRunRecord {
    let running = running_micro_vm(store).await;
    let (blocked, step) =
        apply_run_transition(&running, &RunTransition::RecoveryBlocked(failure), NEXT_TIME)
            .expect("block runner failure");
    store
        .transition_agent_run(run_id(), running.run.revision, blocked.clone(), step)
        .await
        .expect("persist runner failure");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(blocked.ended_at_ms, None);
    blocked
}

#[tokio::test]
async fn confirmed_stop_and_cancel_preserve_blocked_runner_failures() {
    let failures = [
        RunFailure::RunnerLost,
        RunFailure::RunnerStageFailed { stage: shared_errors::MicroVmStage::Stream },
        RunFailure::RunnerExitCode { code: FAILURE_EXIT_CODE },
        RunFailure::RunnerFailed,
        RunFailure::EgressSocketStalled,
    ];
    let mut observed = 0;
    for failure in failures {
        let scratch = tempfile::tempdir().expect("scratch");
        let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
        let blocked = blocked_runner_failure(&store, failure.clone()).await;
        let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
        let handle = RunHandle::micro_vm(run_id(), blocked.run.attempt, backend).expect("handle");
        let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
        let grant = permit_with_fence(FIRST_FENCE);
        assert!(
            lifecycle
                .stop(run_id(), blocked.run.revision, grant.as_ref(), &handle)
                .await
                .expect("stop")
                .confirmed()
        );
        let failed = lifecycle
            .cancel(run_id(), blocked.run.revision, grant.as_ref(), Some(&handle), NEXT_TIME)
            .await
            .expect("cancel stopped runner");
        assert_eq!(failed.run.state, RunState::Failed);
        assert_eq!(failed.run.failure, Some(failure));
        assert_eq!(failed.run.disposition, WorktreeDisposition::RetainedUnknown);
        assert_eq!(failed.ended_at_ms, Some(NEXT_TIME));
        observed += 1;
    }
    assert!(observed > 0);
}

#[tokio::test]
async fn unconfirmed_cancel_keeps_runner_lost_blocked_until_retry_proves_stop() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let blocked = blocked_runner_failure(&store, RunFailure::RunnerLost).await;
    let residue = TeardownResidue { kind: ResidueKind::VmProcess, identifier: WORKTREE.to_owned() };
    let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, teardown(vec![residue]));
    let handle = RunHandle::micro_vm(run_id(), blocked.run.attempt, backend).expect("handle");
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let retained = lifecycle
        .cancel(run_id(), blocked.run.revision, grant.as_ref(), Some(&handle), NEXT_TIME)
        .await
        .expect("unconfirmed cancel");
    assert_eq!(retained.run.state, RunState::RecoveryBlocked);
    assert_eq!(retained.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(retained.run.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(retained.ended_at_ms, None);
    let (interrupted, step) =
        apply_run_transition(&retained, &RunTransition::CancelRequested, NEXT_TIME)
            .expect("interrupted cancel");
    store
        .transition_agent_run(run_id(), retained.run.revision, interrupted.clone(), step)
        .await
        .expect("persist interrupted cancel");
    let recovery = RunLifecycle::new(
        Arc::clone(&store),
        Arc::new(ProviderRunner {
            verdict: RunnerStopVerdict::Unknown,
            loses_recovery_handle: false,
        }),
    );
    let recovery_grant = permit();
    let retained = recovery
        .reconcile_one(
            interrupted,
            scope(&recovery_grant),
            ReconcileObservation::LostHandle,
            NEXT_TIME,
        )
        .await
        .expect("restart without proof");
    assert_eq!(retained.run.state, RunState::RecoveryBlocked);
    assert_eq!(retained.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(retained.ended_at_ms, None);
    let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let stopped = RunHandle::micro_vm(run_id(), retained.run.attempt, backend).expect("handle");
    let failed = lifecycle
        .cancel(run_id(), retained.run.revision, grant.as_ref(), Some(&stopped), NEXT_TIME)
        .await
        .expect("confirmed retry");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(RunFailure::RunnerLost));
    assert_eq!(failed.ended_at_ms, Some(NEXT_TIME));
}

#[tokio::test]
async fn admission_loss_stop_waits_for_publication_before_cancelling() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let running = running_micro_vm(&store).await;
    let (backend, _status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let mut handle = RunHandle::micro_vm(run_id(), running.run.attempt, backend).expect("handle");
    handle.fence_publication_after_stop_for_test();
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let blocked = tokio::time::timeout(
        Duration::from_secs(1),
        lifecycle.cancel_owned_after_admission_loss(
            run_id(),
            running.run.revision,
            grant.as_ref(),
            &handle,
            NEXT_TIME,
        ),
    )
    .await
    .expect("publication handshake deadline")
    .expect("blocked run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
}

#[tokio::test]
async fn vm_exit_with_residue_cannot_complete_run() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let running = running_micro_vm(&store).await;
    let residue = TeardownResidue { kind: ResidueKind::Mount, identifier: WORKTREE.to_owned() };
    let (backend, status) = fake_micro_vm(IsolationClass::MicroVm, teardown(vec![residue]));
    let handle = RunHandle::micro_vm(run_id(), running.run.attempt, backend).expect("handle");
    status.send_replace(RunnerLiveness::Exited(agents::RunnerExitEvidence::MicroVm(
        GuestExit::Code { code: 0 },
    )));
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let blocked = lifecycle
        .settle(run_id(), running.run.revision, grant.as_ref(), &handle, NEXT_TIME)
        .await
        .expect("blocked run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
}

#[tokio::test]
async fn lost_vm_terminal_observation_blocks_running_record() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let running = running_micro_vm(&store).await;
    let (backend, status) = fake_micro_vm(IsolationClass::MicroVm, teardown(Vec::new()));
    let handle = RunHandle::micro_vm(run_id(), running.run.attempt, backend).expect("handle");
    status.send_replace(RunnerLiveness::Unknown);
    assert!(handle.terminal_waiter().await.is_err());
    let lifecycle = RunLifecycle::new(Arc::clone(&store), Arc::new(FakeMicroVmRunner));
    let grant = permit_with_fence(FIRST_FENCE);
    let blocked = lifecycle
        .block_terminal_observation(
            run_id(),
            running.run.revision,
            grant.as_ref(),
            &handle,
            NEXT_TIME,
        )
        .await
        .expect("blocked run");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
    assert_eq!(blocked.ended_at_ms, None);
}

#[tokio::test]
async fn vm_handle_refuses_isolation_mismatch() {
    let (backend, _status) = fake_micro_vm(IsolationClass::DirectProcess, teardown(Vec::new()));
    let result = RunHandle::micro_vm(run_id(), RunAttempt::new(0), backend);
    assert!(matches!(
        result,
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
}

#[tokio::test]
async fn failed_microvm_stage_survives_terminal_settlement() {
    let mut observed = 0;
    for stage in [
        shared_errors::MicroVmStage::Stream,
        shared_errors::MicroVmStage::Egress,
        shared_errors::MicroVmStage::Mount,
        shared_errors::MicroVmStage::Boot,
    ] {
        assert_eq!(
            settle_vm_exit_failure(GuestExit::Failed { stage }).await,
            RunFailure::RunnerStageFailed { stage }
        );
        observed += 1;
    }
    assert!(observed > 0);
}
