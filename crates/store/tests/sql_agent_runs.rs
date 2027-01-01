use crate::sql_support::scratch;
use shared_errors::AgentHistoryRejection;
use shared_errors::{AgentRunError, Error, InvalidRequestSite};
use shared_types::agent_history::{AgentHistoryWorktreeAvailability, AgentRetentionPolicy};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunFailure, RunGroupId,
    RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition, WorktreeId,
};
use shared_types::repository_insights::AgentRunUsage;
use std::path::Path;
use std::sync::{Arc, Barrier};
use store::{AgentRunRecord, SqlStore, open_app_sql_store};

const FIRST_TRANSITION_SEQUENCE: u64 = 2;
const FIRST_MIGRATION_RUN_SEED: u8 = 1;
const SECOND_MIGRATION_RUN_SEED: u8 = 2;
const ADMISSION_ORDER_SEEDS: [u8; 3] = [3, 1, 2];

#[tokio::test]
async fn retired_isolation_labels_load_after_reopen() {
    use store::engine::{AGENT_RUNS, DEFAULT_COMMIT_LIMITS, Engine, RecordKey, WriteSet};

    for label in ["directProcess", "osSandbox"] {
        let directory = scratch();
        let store = open_app_sql_store(directory.path()).expect("store");
        let initial = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
        store.insert_agent_run(initial.clone()).await.expect("insert run");
        let path = store.database_path().to_path_buf();
        drop(store);
        let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("engine");
        let key = RecordKey::new().text(&initial.run.run_id.to_hex());
        let mut stored = engine
            .snapshot()
            .expect("snapshot")
            .get(&AGENT_RUNS, &key)
            .expect("read row")
            .expect("stored run")
            .value;
        stored.required_isolation = label.to_owned();
        stored.actual_isolation = Some(label.to_owned());
        let mut writes = WriteSet::new();
        writes.put(&AGENT_RUNS, &key, &stored).expect("stage old isolation");
        engine.submit(writes).expect("submit").wait().expect("persist");
        engine.close().expect("close engine");
        let reopened = open_app_sql_store(directory.path()).expect("reopen");
        let mut expected = initial;
        expected.run.actual_isolation = Some(IsolationClass::MicroVm);
        assert_eq!(reopened.get_agent_run(expected.run.run_id).await.expect("load run"), expected);
    }
}

#[tokio::test]
async fn agent_run_usage_accumulates_and_stays_in_repository() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let first = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let second =
        record(SECOND_MIGRATION_RUN_SEED, OTHER_REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    store.insert_agent_run(first.clone()).await.expect("first run");
    store.insert_agent_run(second).await.expect("second run");
    let usage = AgentRunUsage {
        input_tokens: Some(12),
        output_tokens: Some(4),
        cached_input_tokens: Some(3),
        cache_creation_input_tokens: Some(2),
        cost_micros_usd: Some(77),
    };
    store.record_agent_run_usage(first.run.run_id, usage).await.expect("record usage");
    store.record_agent_run_usage(first.run.run_id, usage).await.expect("record resumed usage");
    let rows = store.list_agent_run_usage(REPOSITORY.to_owned()).await.expect("repository usage");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, first.run.run_id);
    assert_eq!(rows[0].1.input_tokens, Some(24));
    assert_eq!(rows[0].1.output_tokens, Some(8));
    assert_eq!(rows[0].1.cost_micros_usd, Some(154));
    let foreign_runs = store
        .list_agent_runs(OTHER_REPOSITORY.to_owned(), None, store::AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("foreign runs");
    assert!(!foreign_runs.rows().is_empty());
    let foreign =
        store.list_agent_run_usage(OTHER_REPOSITORY.to_owned()).await.expect("foreign usage");
    assert!(foreign.is_empty());
}

const FIRST_MIGRATION_CREATED_AT_MS: i64 = 10;
const SECOND_MIGRATION_CREATED_AT_MS: i64 = 20;
const REPOSITORY: &str = "repository:agent-runs";
const OTHER_REPOSITORY: &str = "repository:other";
const HISTORY_PAGE_LIMIT: u32 = 10;
const HISTORY_BATCH_LIMIT: u32 = 2;
const HISTORY_AGE_MS: i64 = 100;
const HISTORY_ARTIFACT_BYTES: &[u8] = b"durable artifact";
const RECOVERY_FUTURE_MS: i64 = i64::MAX / 2;
const ADMISSION_CAPACITY: usize = 1;
const ADMISSION_CONTENDERS: usize = 2;
const ADMISSION_OWNER: &str = "test-owner";
const ADMISSION_LEASE: &str = "0123456789abcdef0123456789abcdef";
const ADMISSION_FENCE: u64 = 1;

struct Conn {
    runtime: tokio::runtime::Runtime,
    store: Arc<SqlStore>,
}

impl Conn {
    fn share(&self) -> Self {
        Self { runtime: current_thread_runtime(), store: Arc::clone(&self.store) }
    }
}

fn current_thread_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime")
}

fn open_in(directory: &Path) -> Conn {
    Conn {
        runtime: current_thread_runtime(),
        store: Arc::new(open_app_sql_store(directory).expect("store opened")),
    }
}

struct AgentRunRepository;

impl AgentRunRepository {
    fn insert(conn: &mut Conn, record: &AgentRunRecord) -> shared_errors::Result<()> {
        conn.runtime.block_on(conn.store.insert_agent_run(record.clone()))
    }

    fn get(conn: &mut Conn, run_id: AgentRunId) -> shared_errors::Result<AgentRunRecord> {
        conn.runtime.block_on(conn.store.get_agent_run(run_id))
    }

    fn transition(
        conn: &mut Conn,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
    ) -> shared_errors::Result<AgentRun> {
        conn.runtime.block_on(conn.store.transition_agent_run(
            run_id,
            revision,
            next.clone(),
            step.clone(),
        ))
    }

    fn transition_admitting(
        conn: &mut Conn,
        run_id: AgentRunId,
        revision: u64,
        next: &AgentRunRecord,
        step: &AgentRunStep,
        capacity: usize,
    ) -> shared_errors::Result<AgentRun> {
        conn.runtime.block_on(conn.store.transition_agent_run_admitting(
            run_id,
            revision,
            next.clone(),
            step.clone(),
            capacity,
        ))
    }

    fn list_queued_in_admission_order(
        conn: &mut Conn,
    ) -> shared_errors::Result<Vec<AgentRunRecord>> {
        conn.runtime.block_on(conn.store.list_queued_agent_runs_in_admission_order())
    }

    fn steps_since(
        conn: &mut Conn,
        run_id: AgentRunId,
        after_sequence: Option<u64>,
        limit: u32,
    ) -> shared_errors::Result<Vec<AgentRunStep>> {
        conn.runtime
            .block_on(conn.store.get_agent_run_detail(run_id, after_sequence, None, limit))
            .map(|detail| detail.steps)
    }
}

#[test]
fn concurrent_run_admission_reserves_global_and_repository_capacity() {
    for (second_repository, capacity) in
        [(OTHER_REPOSITORY, ADMISSION_CAPACITY), (REPOSITORY, ADMISSION_CONTENDERS)]
    {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let first = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
        let second =
            record(SECOND_MIGRATION_RUN_SEED, second_repository, SECOND_MIGRATION_CREATED_AT_MS);
        AgentRunRepository::insert(&mut connection, &first).expect("first queued run");
        AgentRunRepository::insert(&mut connection, &second).expect("second queued run");
        let barrier = Arc::new(Barrier::new(ADMISSION_CONTENDERS));
        let writers = [first, second]
            .into_iter()
            .map(|record| {
                let shared = connection.share();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut connection = shared;
                    let (mut preparing, mut step) = advance(
                        &record,
                        RunState::Preparing,
                        RunStepKind::Admission,
                        FIRST_TRANSITION_SEQUENCE,
                    );
                    preparing.run.attempt = RunAttempt::new(record.run.attempt.value() + 1);
                    preparing.lease_id = Some(ADMISSION_LEASE.to_owned());
                    preparing.lease_fence = Some(ADMISSION_FENCE);
                    preparing.owner_instance_id = Some(ADMISSION_OWNER.to_owned());
                    step.attempt = preparing.run.attempt;
                    barrier.wait();
                    AgentRunRepository::transition_admitting(
                        &mut connection,
                        record.run.run_id,
                        record.run.revision,
                        &preparing,
                        &step,
                        capacity,
                    )
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(writers.len(), ADMISSION_CONTENDERS);
        let results = writers
            .into_iter()
            .map(|writer| writer.join().expect("writer completed"))
            .collect::<Vec<_>>();
        assert_eq!(results.len(), ADMISSION_CONTENDERS);
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), ADMISSION_CAPACITY);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(
                    result,
                    Err(Error::AgentRun { reason: AgentRunError::Capacity })
                ))
                .count(),
            ADMISSION_CAPACITY
        );
        let states = [FIRST_MIGRATION_RUN_SEED, SECOND_MIGRATION_RUN_SEED].map(|seed| {
            AgentRunRepository::get(&mut connection, AgentRunId::from_bytes([seed; 16]))
                .expect("persisted run")
                .run
                .state
        });
        assert_eq!(states.iter().filter(|state| **state == RunState::Preparing).count(), 1);
        assert_eq!(states.iter().filter(|state| **state == RunState::Queued).count(), 1);
    }
}

#[test]
fn queued_cancel_and_admission_each_settle_in_one_conditional_transition() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &initial).expect("queued run");
    let (cancelled, cancel_step) =
        advance(&initial, RunState::Cancelled, RunStepKind::Stop, FIRST_TRANSITION_SEQUENCE);
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        initial.run.revision,
        &cancelled,
        &cancel_step,
    )
    .expect("queued cancel");
    let steps = AgentRunRepository::steps_since(
        &mut connection,
        initial.run.run_id,
        Some(0),
        HISTORY_PAGE_LIMIT,
    )
    .expect("cancel steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[1].run_state, RunState::Cancelled);
    let (mut preparing, mut admission_step) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    preparing.run.attempt = RunAttempt::new(initial.run.attempt.value() + 1);
    preparing.lease_id = Some(ADMISSION_LEASE.to_owned());
    preparing.lease_fence = Some(ADMISSION_FENCE);
    preparing.owner_instance_id = Some(ADMISSION_OWNER.to_owned());
    admission_step.attempt = preparing.run.attempt;
    assert!(matches!(
        AgentRunRepository::transition_admitting(
            &mut connection,
            initial.run.run_id,
            initial.run.revision,
            &preparing,
            &admission_step,
            ADMISSION_CAPACITY,
        ),
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));

    let second =
        record(SECOND_MIGRATION_RUN_SEED, OTHER_REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &second).expect("second queued run");
    let (mut admitted, mut admitted_step) =
        advance(&second, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    admitted.run.attempt = RunAttempt::new(second.run.attempt.value() + 1);
    admitted.lease_id = Some(ADMISSION_LEASE.to_owned());
    admitted.lease_fence = Some(ADMISSION_FENCE);
    admitted.owner_instance_id = Some(ADMISSION_OWNER.to_owned());
    admitted_step.attempt = admitted.run.attempt;
    AgentRunRepository::transition_admitting(
        &mut connection,
        second.run.run_id,
        second.run.revision,
        &admitted,
        &admitted_step,
        ADMISSION_CAPACITY,
    )
    .expect("admission wins");
    let (cancelled_second, cancel_step_second) =
        advance(&second, RunState::Cancelled, RunStepKind::Stop, FIRST_TRANSITION_SEQUENCE);
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            second.run.run_id,
            second.run.revision,
            &cancelled_second,
            &cancel_step_second,
        ),
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));
    let second_steps = AgentRunRepository::steps_since(
        &mut connection,
        second.run.run_id,
        Some(0),
        HISTORY_PAGE_LIMIT,
    )
    .expect("admission steps");
    assert_eq!(second_steps.len(), 2);
    assert_eq!(second_steps[1].run_state, RunState::Preparing);
}

fn record(seed: u8, repository_id: &str, created_at_ms: i64) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: repository_id.to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms,
            updated_at_ms: created_at_ms,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: format!("task-{seed}"),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

#[test]
fn queued_runs_follow_durable_admission_order_when_timestamps_tie() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let created_at_ms = FIRST_MIGRATION_CREATED_AT_MS;
    for seed in ADMISSION_ORDER_SEEDS {
        AgentRunRepository::insert(&mut connection, &record(seed, REPOSITORY, created_at_ms))
            .expect("insert queued run");
    }
    let queued = AgentRunRepository::list_queued_in_admission_order(&mut connection)
        .expect("queued admission order");
    assert_eq!(queued.len(), ADMISSION_ORDER_SEEDS.len());
    let actual = queued.iter().map(|record| record.run.run_id).collect::<Vec<_>>();
    let expected = ADMISSION_ORDER_SEEDS.map(|seed| AgentRunId::from_bytes([seed; 16]));
    assert_eq!(actual, expected);
}

#[test]
fn run_history_and_artifacts_survive_restart_and_removed_worktree() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(31, REPOSITORY, 10);
    let run_id = initial.run.run_id;
    runtime.block_on(store.insert_agent_run(initial.clone())).expect("insert run");
    let worktree = directory.path().join("removed-worktree");
    std::fs::create_dir(&worktree).expect("worktree fixture");
    let (mut preparing, mut admission) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, 2);
    preparing.run.attempt = RunAttempt::new(1);
    admission.attempt = preparing.run.attempt;
    runtime
        .block_on(store.transition_agent_run(run_id, 0, preparing.clone(), admission))
        .expect("prepare run");
    let (mut owned, created) =
        advance(&preparing, RunState::Preparing, RunStepKind::WorktreeCreate, 3);
    owned.run.worktree_id = Some(WorktreeId::from_bytes([31; 16]));
    owned.run.worktree_path = Some(worktree.to_str().expect("worktree path").to_owned());
    owned.worktree_admin_identity = Some("recorded-admin".to_owned());
    owned.run.disposition = WorktreeDisposition::Active;
    runtime
        .block_on(store.transition_agent_run(run_id, 1, owned.clone(), created))
        .expect("record worktree");
    std::fs::remove_dir(&worktree).expect("remove worktree fixture");
    let missing = runtime
        .block_on(store.get_agent_run_detail(run_id, None, None, HISTORY_PAGE_LIMIT))
        .expect("history while worktree is missing");
    assert_eq!(missing.worktree_availability, AgentHistoryWorktreeAvailability::Missing);
    let (mut failed, ended) = advance(&owned, RunState::Failed, RunStepKind::Execution, 4);
    failed.run.failure = Some(RunFailure::RunnerLost);
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    runtime
        .block_on(store.transition_agent_run(run_id, 2, failed.clone(), ended))
        .expect("finish run");
    let (mut removed, cleanup) =
        advance(&failed, RunState::Failed, RunStepKind::WorktreeCleanup, 5);
    removed.run.disposition = WorktreeDisposition::Removed;
    runtime
        .block_on(store.transition_agent_run(run_id, 3, removed, cleanup))
        .expect("record removal");
    let artifact = runtime
        .block_on(store.write_agent_artifact(
            directory.path(),
            run_id,
            Some(5),
            "log".to_owned(),
            HISTORY_ARTIFACT_BYTES.to_vec(),
            11,
        ))
        .expect("write artifact");
    runtime.block_on(store.close()).expect("close owner");
    let reopened = store::open_app_sql_store(directory.path()).expect("reopened store");
    let detail = runtime
        .block_on(reopened.get_agent_run_detail(run_id, None, None, HISTORY_PAGE_LIMIT))
        .expect("detail after restart");
    assert_eq!(detail.run.run_id, run_id);
    assert_eq!(detail.run.disposition, WorktreeDisposition::Removed);
    assert_eq!(detail.worktree_availability, AgentHistoryWorktreeAvailability::Removed);
    assert_eq!(detail.run.worktree_path.as_deref(), worktree.to_str());
    assert_eq!(detail.steps.len(), 5);
    assert_eq!(detail.artifacts.len(), 1);
    assert_eq!(detail.artifacts[0], artifact);
    let chunk = runtime
        .block_on(reopened.read_agent_artifact_chunk(directory.path(), artifact.id, 0, 1024))
        .expect("artifact after restart");
    assert_eq!(chunk.bytes, HISTORY_ARTIFACT_BYTES);
}

#[test]
fn artifact_digest_mismatch_is_typed() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(32, REPOSITORY, 10);
    runtime.block_on(store.insert_agent_run(initial.clone())).expect("run");
    let artifact = runtime
        .block_on(store.write_agent_artifact(
            directory.path(),
            initial.run.run_id,
            None,
            "log".to_owned(),
            HISTORY_ARTIFACT_BYTES.to_vec(),
            11,
        ))
        .expect("artifact");
    std::fs::write(
        directory.path().join("agent-artifacts").join(&artifact.id),
        b"corrupt artifact",
    )
    .expect("tamper fixture");
    let result =
        runtime.block_on(store.read_agent_artifact_chunk(directory.path(), artifact.id, 0, 1024));
    assert!(matches!(
        result,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::ArtifactDigestMismatch { .. } })
    ));
}

#[test]
fn retention_policy_prunes_terminal_runs_in_bounded_batches() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let fixtures =
        [record(33, REPOSITORY, 10), record(34, REPOSITORY, 20), record(35, REPOSITORY, 30)];
    assert_eq!(fixtures.len(), 3);
    for fixture in &fixtures {
        runtime.block_on(store.insert_agent_run(fixture.clone())).expect("insert run");
        let (next, step) = advance(fixture, RunState::Failed, RunStepKind::Execution, 2);
        runtime
            .block_on(store.transition_agent_run(fixture.run.run_id, 0, next, step))
            .expect("terminal transition");
    }
    let expired_artifact = runtime
        .block_on(store.write_agent_artifact(
            directory.path(),
            fixtures[0].run.run_id,
            Some(2),
            "log".to_owned(),
            HISTORY_ARTIFACT_BYTES.to_vec(),
            12,
        ))
        .expect("expired artifact");
    let artifact_path = directory.path().join("agent-artifacts").join(&expired_artifact.id);
    assert!(artifact_path.is_file());
    let policy = AgentRetentionPolicy { terminal_run_age_ms: HISTORY_AGE_MS, max_terminal_runs: 1 };
    let clock = runtime.block_on(store.agent_run_event_clock()).expect("clock");
    let first = runtime
        .block_on(store.sweep_agent_retention(directory.path(), policy, 40, HISTORY_BATCH_LIMIT))
        .expect("retention sweep");
    assert_eq!(first.removed_runs, HISTORY_BATCH_LIMIT);
    assert!(runtime.block_on(store.agent_run_event_clock()).expect("clock") > clock);
    assert!(!artifact_path.exists());
    let page = runtime
        .block_on(store.list_agent_runs(REPOSITORY.to_owned(), None, HISTORY_PAGE_LIMIT))
        .expect("remaining runs");
    assert_eq!(page.rows().len(), 1);
}

#[test]
fn interrupted_retention_reclaims_unreferenced_artifact_file() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let policy = AgentRetentionPolicy { terminal_run_age_ms: HISTORY_AGE_MS, max_terminal_runs: 1 };
    runtime
        .block_on(store.sweep_agent_retention(directory.path(), policy, 100, HISTORY_BATCH_LIMIT))
        .expect("create artifact root");
    let orphan = directory.path().join("agent-artifacts").join("f".repeat(32));
    std::fs::write(&orphan, HISTORY_ARTIFACT_BYTES).expect("orphan fixture");
    assert!(orphan.is_file());
    runtime
        .block_on(store.sweep_agent_retention(
            directory.path(),
            policy,
            RECOVERY_FUTURE_MS,
            HISTORY_BATCH_LIMIT,
        ))
        .expect("recover interrupted sweep");
    assert!(!orphan.exists());
}

fn advance(
    current: &AgentRunRecord,
    state: RunState,
    kind: RunStepKind,
    sequence: u64,
) -> (AgentRunRecord, AgentRunStep) {
    let mut next = current.clone();
    next.run.state = state;
    next.run.revision += 1;
    next.run.updated_at_ms += 1;
    let step = AgentRunStep {
        run_id: next.run.run_id,
        sequence,
        event_sequence: 0,
        attempt: next.run.attempt,
        revision: next.run.revision,
        run_state: state,
        kind,
        state: RunStepState::Succeeded,
        started_at_ms: next.run.updated_at_ms,
        finished_at_ms: Some(next.run.updated_at_ms),
        failure: None,
    };
    (next, step)
}

#[test]
fn agent_run_cas_rejects_stale_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(3, REPOSITORY, 30);
    AgentRunRepository::insert(&mut connection, &initial).expect("run inserted");

    let barrier = Arc::new(Barrier::new(2));
    let writers = (0..2)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let shared = connection.share();
            let initial = initial.clone();
            std::thread::spawn(move || {
                let mut connection = shared;
                let (next, step) =
                    advance(&initial, RunState::Preparing, RunStepKind::Admission, 2);
                barrier.wait();
                AgentRunRepository::transition(&mut connection, initial.run.run_id, 0, &next, &step)
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(writers.len(), 2);
    let results = writers
        .into_iter()
        .map(|writer| writer.join().expect("writer completed"))
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 2);
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
            ))
            .count(),
        1
    );

    let current =
        AgentRunRepository::get(&mut connection, initial.run.run_id).expect("current run");
    assert_eq!(current.run.revision, 1);
    let steps = AgentRunRepository::steps_since(&mut connection, initial.run.run_id, Some(0), 10)
        .expect("committed steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].sequence, 1);
    assert_eq!(steps[1].sequence, 2);
}

#[test]
fn agent_run_failure_site_and_legacy_code_round_trip() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(31, REPOSITORY, 30);
    AgentRunRepository::insert(&mut connection, &initial).expect("queued run");
    let (mut failed, mut step) = advance(&initial, RunState::Failed, RunStepKind::Reconcile, 2);
    let failure = RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge);
    failed.run.failure = Some(failure.clone());
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    step.state = RunStepState::Failed;
    step.failure = Some(failure.clone());
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        initial.run.revision,
        &failed,
        &step,
    )
    .expect("persist site-bearing failure");
    drop(connection);

    let mut reopened = open_in(directory.path());
    let stored = AgentRunRepository::get(&mut reopened, initial.run.run_id).expect("failed run");
    assert_eq!(stored.run.failure, Some(failure.clone()));
    let steps = AgentRunRepository::steps_since(&mut reopened, initial.run.run_id, Some(0), 10)
        .expect("failed run steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[1].failure, Some(failure));
}

#[test]
fn a_pausing_run_can_be_cancelled() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut current = record(11, REPOSITORY, 110);
    AgentRunRepository::insert(&mut connection, &current).expect("run inserted");
    let steps = [
        (RunState::Preparing, RunStepKind::Admission),
        (RunState::Running, RunStepKind::RunnerStart),
        (RunState::Pausing, RunStepKind::Pause),
        (RunState::Cancelling, RunStepKind::Stop),
    ];
    for (sequence, (state, kind)) in (2..).zip(steps) {
        let (mut next, mut step) = advance(&current, state, kind, sequence);
        if state == RunState::Preparing {
            next.run.attempt = RunAttempt::new(1);
            step.attempt = next.run.attempt;
        }
        AgentRunRepository::transition(
            &mut connection,
            current.run.run_id,
            current.run.revision,
            &next,
            &step,
        )
        .expect("legal step");
        current = next;
    }
}

#[test]
fn agent_run_rejects_illegal_state_and_terminal_mutation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(9, REPOSITORY, 90);
    AgentRunRepository::insert(&mut connection, &initial).expect("run inserted");

    let (wrong_step, cleanup_step) =
        advance(&initial, RunState::Preparing, RunStepKind::WorktreeCleanup, 2);
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            initial.run.run_id,
            initial.run.revision,
            &wrong_step,
            &cleanup_step,
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } })
    ));

    let (mut wrong_worktree, step) = advance(&initial, RunState::Cancelling, RunStepKind::Stop, 2);
    wrong_worktree.run.worktree_id =
        Some(shared_types::agent_runtime::WorktreeId::from_bytes([9; 16]));
    wrong_worktree.run.worktree_path = Some("/tmp/agent-run".to_owned());
    wrong_worktree.worktree_admin_identity = Some("admin".to_owned());
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            initial.run.run_id,
            initial.run.revision,
            &wrong_worktree,
            &step,
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::StoredRunRecord }
        })
    ));

    let (cancelling, stop_step) = advance(&initial, RunState::Cancelling, RunStepKind::Stop, 2);
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        initial.run.revision,
        &cancelling,
        &stop_step,
    )
    .expect("cancel intent");
    let (cancelled, settled_step) = advance(&cancelling, RunState::Cancelled, RunStepKind::Stop, 3);
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        cancelling.run.revision,
        &cancelled,
        &settled_step,
    )
    .expect("cancel settled");

    let (mut changed, cleanup_step) =
        advance(&cancelled, RunState::Cancelled, RunStepKind::WorktreeCleanup, 4);
    changed.owner_instance_id = Some("replacement".to_owned());
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            initial.run.run_id,
            cancelled.run.revision,
            &changed,
            &cleanup_step,
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::StoredRunRecord }
        })
    ));
    let steps = AgentRunRepository::steps_since(&mut connection, initial.run.run_id, Some(0), 10)
        .expect("steps read");
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[2].kind, RunStepKind::Stop);
}

#[tokio::test]
async fn runs_of_all_repositories_page_newest_first_and_replay_together() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let older = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let newer = record(SECOND_MIGRATION_RUN_SEED, OTHER_REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    store.insert_agent_run(older.clone()).await.expect("older run");
    store.insert_agent_run(newer.clone()).await.expect("newer run");

    let first = store.list_all_agent_runs(None, 1).await.expect("first page");
    let (first_rows, cursor) = first.into_parts();
    assert_eq!(first_rows, vec![newer.run.clone()]);
    let second = store.list_all_agent_runs(cursor, 1).await.expect("second page");
    let (second_rows, end) = second.into_parts();
    assert_eq!(second_rows, vec![older.run.clone()]);
    assert_eq!(end, None);

    let events =
        store.all_agent_run_events_since(0, store::AGENT_RUN_PAGE_LIMIT).await.expect("events");
    let mut replayed: Vec<AgentRunId> = events.iter().map(|event| event.run_id).collect();
    replayed.sort_by_key(|run_id| run_id.to_hex());
    assert_eq!(replayed, vec![older.run.run_id, newer.run.run_id]);
}
