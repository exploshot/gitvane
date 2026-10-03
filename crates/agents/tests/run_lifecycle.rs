use agents::{
    DirectProcessRunner, LeaseError, LeaseId, LeaseService, PublicationPermit,
    ReconcileObservation, RepositoryLeaseControlRecord, RepositoryLeaseFence, RepositoryLeaseGrant,
    RepositoryLeaseHolder, RepositoryLeasePermit, RepositoryLeaseStatus, RunLifecycle,
    RunTransition, SystemLeaseClock, apply_run_transition,
};
use git_engine::AgentWorktreeIdentity;
use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunFailure, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::{AgentRunRecord, open_app_sql_store};

const FIRST_TIME: i64 = 100;
const NEXT_TIME: i64 = 101;
const FIRST_FENCE: u64 = 1;
const NEXT_FENCE: u64 = 2;
const STATE_COUNT: usize = 10;
const EVENT_COUNT: usize = 13;
const LEGAL_COUNT: usize = 31;
const ILLEGAL_COUNT: usize = STATE_COUNT * EVENT_COUNT - LEGAL_COUNT;
const LEASE_ID: &str = "0123456789abcdef0123456789abcdef";
const OWNER: &str = "agent";
const TASK: &str = "task";
const REPOSITORY_ID: &str = "/repository/common";
const WORKTREE_PATH: &str = "/repository/runs/00000000000000000000000000000001";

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
            created_at_ms: FIRST_TIME,
            updated_at_ms: FIRST_TIME,
        },
        task_ref: TASK.to_owned(),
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
        RunTransition::WorktreeCreated(identity(REPOSITORY_ID, WORKTREE_PATH)),
        RunTransition::Started(IsolationClass::DirectProcess),
        RunTransition::PauseRequested,
        RunTransition::Paused,
        RunTransition::Resume {
            lease_id: LEASE_ID.to_owned(),
            fence: RepositoryLeaseFence::new(NEXT_FENCE).expect("fence"),
            owner_instance_id: OWNER.to_owned(),
        },
        RunTransition::CancelRequested,
        RunTransition::Cancelled,
        RunTransition::Completed,
        RunTransition::Failed(RunFailure::RunnerLost),
        RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
        RunTransition::Requeued,
        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
    ]
}

fn allowed(state: RunState, event: usize) -> bool {
    use RunState::*;
    match state {
        Queued => matches!(event, 0 | 6 | 9 | 10),
        Preparing => matches!(event, 1 | 2 | 6 | 9 | 10),
        Running => matches!(event, 3 | 6 | 8 | 9 | 10),
        Pausing => matches!(event, 4 | 9 | 10),
        Paused => matches!(event, 5 | 6 | 9 | 10),
        Cancelling => matches!(event, 7 | 9 | 10),
        Completed | Failed | Cancelled => event == 12,
        RecoveryBlocked => matches!(event, 6 | 9 | 10 | 11),
    }
}

#[test]
fn transition_matrix_covers_every_state_and_event() {
    let states = [
        RunState::Queued,
        RunState::Preparing,
        RunState::Running,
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
            let worktree_path = if state == RunState::Preparing && index == 1 {
                None
            } else if state == RunState::Queued {
                None
            } else {
                Some(WORKTREE_PATH)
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
    TestPermit(RepositoryLeaseGrant::new(repository_id.to_path_buf(), control).expect("grant"))
}

fn lifecycle(store: Arc<store::SqlStore>) -> RunLifecycle {
    let leases = Arc::new(
        LeaseService::new(1, Arc::new(SystemLeaseClock::default())).expect("lease service"),
    );
    RunLifecycle::new(store, Arc::new(DirectProcessRunner::new(leases)))
}

#[tokio::test]
async fn store_conflict_and_cancel_intent_are_typed_and_idempotent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let record = record(RunState::Queued, REPOSITORY_ID, None);
    store.insert_agent_run(record.clone()).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let active =
        lifecycle.transition(run_id(), 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    assert_eq!(active.run.state, RunState::Preparing);
    assert!(matches!(
        lifecycle.transition(run_id(), 0, RunTransition::CancelRequested, NEXT_TIME).await,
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
async fn reconciliation_fails_a_vanished_worktree_with_retained_disposition() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let runs_root = scratch.path().join("runs");
    std::fs::create_dir(&runs_root).expect("runs root");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let repository_id = repository.commondir().canonicalize().expect("common dir");
    let repository_id_text = repository_id.to_str().expect("UTF-8 repository path");
    let worktree_path = runs_root.join(run_id().to_hex());
    let worktree_path_text = worktree_path.to_str().expect("UTF-8 worktree path");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    let initial = record(RunState::Queued, repository_id_text, None);
    store.insert_agent_run(initial).await.expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared =
        lifecycle.transition(run_id(), 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let recorded = lifecycle
        .transition(
            run_id(),
            prepared.run.revision,
            RunTransition::WorktreeCreated(identity(repository_id_text, worktree_path_text)),
            NEXT_TIME,
        )
        .await
        .expect("record worktree identity");
    let lease = permit(&repository_id, &worktree_path, NEXT_FENCE);
    let settled = lifecycle
        .reconcile_one(
            recorded,
            repository_path.to_str().expect("UTF-8 checkout"),
            &runs_root,
            &lease,
            ReconcileObservation::StoppedAndFenced,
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
        lifecycle.transition(run_id(), 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE);
    let blocked = lifecycle
        .reconcile_one(
            prepared.clone(),
            REPOSITORY_ID,
            Path::new("/repository/runs"),
            &lease,
            ReconcileObservation::Unknown,
            NEXT_TIME,
        )
        .await
        .expect("blocked");
    assert_eq!(blocked.run.state, RunState::RecoveryBlocked);
    assert_eq!(blocked.run.failure, Some(RunFailure::StopUnconfirmed));
    let repeated = lifecycle
        .reconcile_one(
            blocked.clone(),
            REPOSITORY_ID,
            Path::new("/repository/runs"),
            &lease,
            ReconcileObservation::Unknown,
            NEXT_TIME,
        )
        .await
        .expect("idempotent block");
    assert_eq!(repeated.run.revision, blocked.run.revision);
    let failed = lifecycle
        .reconcile_one(
            blocked,
            REPOSITORY_ID,
            Path::new("/repository/runs"),
            &lease,
            ReconcileObservation::StoppedAndFenced,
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
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared =
        lifecycle.transition(run_id(), 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = permit(Path::new(REPOSITORY_ID), Path::new(WORKTREE_PATH), NEXT_FENCE);
    let failed = lifecycle
        .reconcile_one(
            prepared,
            REPOSITORY_ID,
            Path::new("/repository/runs"),
            &lease,
            ReconcileObservation::StoppedAndFenced,
            NEXT_TIME,
        )
        .await
        .expect("reconciled");
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.failure, Some(RunFailure::RunnerLost));
}

#[test]
fn pause_resume_and_cancel_keep_identity_and_advance_attempts() {
    let running = record(RunState::Running, REPOSITORY_ID, Some(WORKTREE_PATH));
    let (pausing, _) = apply_run_transition(&running, &RunTransition::PauseRequested, NEXT_TIME)
        .expect("pause intent");
    let (paused, _) =
        apply_run_transition(&pausing, &RunTransition::Paused, NEXT_TIME).expect("paused");
    let resumed = RunTransition::Resume {
        lease_id: LEASE_ID.to_owned(),
        fence: RepositoryLeaseFence::new(NEXT_FENCE).expect("fence"),
        owner_instance_id: OWNER.to_owned(),
    };
    let (queued, _) = apply_run_transition(&paused, &resumed, NEXT_TIME).expect("resumed");
    assert_eq!(queued.run.run_id, running.run.run_id);
    assert_eq!(queued.run.worktree_id, running.run.worktree_id);
    assert_eq!(queued.run.worktree_path, running.run.worktree_path);
    assert_eq!(queued.run.attempt.value(), running.run.attempt.value() + 1);
    assert_eq!(queued.lease_fence, Some(NEXT_FENCE));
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

#[tokio::test]
async fn orphan_recovery_refuses_an_unmatched_worktree() {
    let scratch = tempfile::tempdir().expect("scratch");
    let repository_path = scratch.path().join("repository");
    let runs_root = scratch.path().join("runs");
    std::fs::create_dir(&runs_root).expect("runs root");
    let repository = git2::Repository::init(&repository_path).expect("repository");
    let repository_id = repository.commondir().canonicalize().expect("common dir");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("SQL store"));
    store
        .insert_agent_run(record(RunState::Queued, repository_id.to_str().expect("UTF-8"), None))
        .await
        .expect("insert");
    let lifecycle = lifecycle(Arc::clone(&store));
    let prepared =
        lifecycle.transition(run_id(), 0, events().remove(0), NEXT_TIME).await.expect("prepare");
    let lease = permit(&repository_id, &runs_root.join(run_id().to_hex()), NEXT_FENCE);
    assert!(matches!(
        lifecycle
            .recover_orphan(
                run_id(),
                prepared.run.revision,
                repository_path.to_str().expect("UTF-8 checkout"),
                &runs_root,
                &lease,
                NEXT_TIME,
            )
            .await,
        Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } })
    ));
    let retained = store.get_agent_run(run_id()).await.expect("unchanged row");
    assert_eq!(retained.run.revision, prepared.run.revision);
}
