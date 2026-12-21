use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Barrier};

use shared_errors::AgentHistoryRejection;
use shared_errors::{AgentRunError, AgentRunOutputInvalidCause, Error, InvalidRequestSite};
use shared_types::agent_history::{AgentHistoryWorktreeAvailability, AgentRetentionPolicy};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunPage, AgentRunStep, CliExitDiagnostic, IsolationClass,
    RelayEndReason, RunAttempt, RunFailure, RunGroupId, RunKind, RunState, RunStepKind,
    RunStepState, WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::microvm::{EGRESS_HTTPS_PORT, EgressDenyReason};
use shared_types::repository_insights::AgentRunUsage;
use store::{
    AGENT_ARTIFACTS_PER_RUN_MAX, AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX, AGENT_RUN_PAGE_LIMIT,
    AgentArtifactWriteInput, AgentEgressDenialRecordInput, AgentRunRecord, AgentRunRecordPage,
    BusFixture, NewMicroVmRecord, SqlStore, StoredAgentRun, StoredBusDeliveryRow, StoredBusMessage,
    StoredBusPrincipal, StoredBusThread, open_app_sql_store,
};

use crate::sql_support::scratch;

const AGENT_SESSION_KIND: &str = "agent_session";
const SOURCE_WORKTREE: &str = "/tmp/gitvane-agent-source";
const FIRST_TRANSITION_SEQUENCE: u64 = 2;
const SECOND_TRANSITION_SEQUENCE: u64 = 3;
const GUEST_FAILURE_EXIT_CODE: i32 = 7;
const MIGRATION_READ_LIMIT: u32 = 10;
const FIRST_MIGRATION_RUN_SEED: u8 = 1;
const SECOND_MIGRATION_RUN_SEED: u8 = 2;
const ADMISSION_ORDER_SEEDS: [u8; 3] = [3, 1, 2];
const AUTHOR_ADMISSION_CASES: [(RunKind, RunKind, usize, bool); 4] = [
    (RunKind::Author, RunKind::Author, ADMISSION_CONTENDERS, true),
    (RunKind::Author, RunKind::LocalTask, ADMISSION_CONTENDERS, false),
    (RunKind::LocalTask, RunKind::Author, ADMISSION_CONTENDERS, false),
    (RunKind::Author, RunKind::Author, ADMISSION_CAPACITY, false),
];

#[tokio::test]
async fn metrics_list_and_history_agree_with_paginated_steps() {
    use shared_types::agent_run_metrics::AgentRunMetrics;

    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut expected = Vec::new();
    for seed in ADMISSION_ORDER_SEEDS {
        let initial = record(seed, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
        let run_id = initial.run.run_id;
        store.insert_agent_run(initial.clone()).await.expect("insert run");
        let (preparing, step) = advance(
            &initial,
            RunState::Preparing,
            RunStepKind::Admission,
            FIRST_TRANSITION_SEQUENCE,
        );
        store
            .transition_agent_run(run_id, initial.run.revision, preparing, step)
            .await
            .expect("prepare run");
        let usage = AgentRunUsage {
            input_tokens: Some(u64::from(seed)),
            output_tokens: None,
            cached_input_tokens: None,
            cache_creation_input_tokens: None,
            cost_micros_usd: None,
        };
        store.record_agent_run_usage(run_id, usage).await.expect("record usage");
        let detail = store
            .get_agent_run_detail(run_id, None, None, HISTORY_PAGE_LIMIT)
            .await
            .expect("history metrics");
        assert_eq!(detail.steps.len(), FIRST_TRANSITION_SEQUENCE as usize);
        assert!(detail.next_step_sequence.is_none());
        let observed = AgentRunMetrics::observe(detail.run.state, &detail.steps, Some(usage));
        assert_eq!(detail.metrics, observed);
        expected.push((run_id, observed));
    }
    assert!(expected.len() >= PAGE_FIXTURE_FLOOR as usize);
    let rows = store
        .list_agent_run_metrics(REPOSITORY.to_owned(), expected.iter().map(|(id, _)| *id).collect())
        .await
        .expect("listed metrics");
    assert_eq!(rows.len(), expected.len());
    assert_eq!(rows, expected);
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

#[tokio::test]
async fn agent_run_usage_keeps_omitted_fields_null_across_accumulation() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    store.insert_agent_run(run.clone()).await.expect("run");
    store
        .record_agent_run_usage(
            run.run.run_id,
            AgentRunUsage {
                input_tokens: Some(5),
                output_tokens: None,
                cached_input_tokens: None,
                cache_creation_input_tokens: None,
                cost_micros_usd: None,
            },
        )
        .await
        .expect("first partial report");
    store
        .record_agent_run_usage(
            run.run.run_id,
            AgentRunUsage {
                input_tokens: None,
                output_tokens: Some(0),
                cached_input_tokens: None,
                cache_creation_input_tokens: None,
                cost_micros_usd: None,
            },
        )
        .await
        .expect("second partial report");
    let rows = store.list_agent_run_usage(REPOSITORY.to_owned()).await.expect("reported usage");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, run.run.run_id);
    assert_eq!(rows[0].1.input_tokens, Some(5));
    assert_eq!(rows[0].1.output_tokens, Some(0));
    assert_eq!(rows[0].1.cached_input_tokens, None);
    assert_eq!(rows[0].1.cache_creation_input_tokens, None);
}
const REQUEUE_ORDER_SEEDS: [u8; 3] = [40, 41, 42];
const FIRST_MIGRATION_CREATED_AT_MS: i64 = 10;
const INVALID_HISTORY_TIMESTAMP_MS: i64 = -1;
const SECOND_MIGRATION_CREATED_AT_MS: i64 = 20;
const PAGE_FIXTURE_FLOOR: i64 = 2;
const PAGE_POPULATION: i64 = 3;
const RECONCILE_POPULATION: i64 = 3;
const PAGE_SIZE: u32 = 2;
const OVERSIZE_METADATA_BYTES: usize = 4097;
const OVERSIZE_CURSOR_BYTES: usize = 65;
const REPOSITORY: &str = "repository:agent-runs";
const OTHER_REPOSITORY: &str = "repository:other";
const HISTORY_PAGE_LIMIT: u32 = 10;
const HISTORY_BATCH_LIMIT: u32 = 2;
const HISTORY_AGE_MS: i64 = 100;
const HISTORY_ARTIFACT_BYTES: &[u8] = b"durable artifact";
const HISTORY_OUTPUT_KIND: &str = "run-output-1";
const HISTORY_SERIAL_KIND: &str = "guest-serial-tail-1";
const HISTORY_STDERR_KIND: &str = "cli-stderr-tail-1";
const HISTORY_OUTPUT_TIMESTAMP_BASE: i64 = 1000;
const HISTORY_EGRESS_DENIAL_HOST: &str = "blocked.example.test";
const HISTORY_EGRESS_DENIAL_SEQUENCE: u64 = SECOND_TRANSITION_SEQUENCE + 1;
const HISTORY_REASON_VARIANT_INDEX: usize = 1;
const HISTORY_PORT_VARIANT_INDEX: usize = 2;
const RECOVERY_FUTURE_MS: i64 = i64::MAX / 2;
const SINGLE_ORPHAN_SCAN_BATCH: u32 = 1;
const ARTIFACT_ID_HEX_BYTES: usize = 32;
const ORPHAN_SCAN_NOISE_ENTRIES: usize = 8;
const UNEXPIRED_ORPHAN_SCAN_MS: i64 = 100;
const WAITING_RESET_AT_MS: i64 = 100;
const RESUME_SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";
const SESSION_WAKE_RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN_DISPLAY_NAME: &str = "Ada Reviewer";
const ORIGIN_PROVIDER: &str = "OpenAI";
const ORIGIN_TICKET_REF: &str = "NGG-1729";
const SESSION_WAKE_DELIVERY_ID: &str = "session-wake-delivery";
const WAITING_STEP_SEQUENCE: u64 = SECOND_TRANSITION_SEQUENCE + 1;
const ARTIFACT_OWNER_RUN_SEED: u8 = 33;
const ARTIFACT_OTHER_RUN_SEED: u8 = 34;
const ADMISSION_CAPACITY: usize = 1;
const ADMISSION_CONTENDERS: usize = 2;
const ADMISSION_OUTPUT_CAPACITY: usize = 4;
const ADMISSION_OWNER: &str = "test-owner";
const ADMISSION_LEASE: &str = "0123456789abcdef0123456789abcdef";
const ADMISSION_FENCE: u64 = 1;
const EGRESS_DENIAL_FLOOD_COUNT: i64 = 3;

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
        output_capacity: usize,
    ) -> shared_errors::Result<AgentRun> {
        conn.runtime.block_on(conn.store.transition_agent_run_admitting(
            run_id,
            revision,
            next.clone(),
            step.clone(),
            capacity,
            output_capacity,
        ))
    }

    fn list(
        conn: &mut Conn,
        repository_id: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> shared_errors::Result<AgentRunPage> {
        conn.runtime.block_on(conn.store.list_agent_runs(
            repository_id.to_owned(),
            cursor.map(str::to_owned),
            limit,
        ))
    }

    fn list_reconcile(
        conn: &mut Conn,
        cursor: Option<&str>,
        limit: u32,
    ) -> shared_errors::Result<AgentRunRecordPage> {
        conn.runtime
            .block_on(conn.store.list_agent_runs_for_reconcile(cursor.map(str::to_owned), limit))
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
        conn.runtime.block_on(conn.store.list_agent_run_steps(
            run_id,
            after_sequence.unwrap_or_default(),
            limit,
        ))
    }

    fn events_since(
        conn: &mut Conn,
        repository_id: &str,
        sequence: u64,
        limit: u32,
    ) -> shared_errors::Result<Vec<shared_types::agent_runtime::AgentRunEvent>> {
        conn.runtime.block_on(conn.store.agent_run_events_since(
            repository_id.to_owned(),
            sequence,
            limit,
        ))
    }

    fn reserve_pending_output(
        conn: &mut Conn,
        run_id: AgentRunId,
        capacity: usize,
    ) -> shared_errors::Result<()> {
        conn.runtime.block_on(conn.store.reserve_agent_run_pending_output(run_id, capacity))
    }

    fn promote_pending_output(conn: &mut Conn, run_id: AgentRunId) -> shared_errors::Result<()> {
        conn.runtime.block_on(conn.store.promote_agent_run_pending_output_for_test(run_id))
    }

    fn has_unread_output(conn: &mut Conn, run_id: AgentRunId) -> shared_errors::Result<bool> {
        conn.runtime.block_on(conn.store.agent_run_has_unread_output(run_id))
    }

    fn unread_output_count(conn: &mut Conn) -> shared_errors::Result<usize> {
        conn.runtime.block_on(conn.store.unread_agent_run_output_count())
    }

    fn consume_unread_output(conn: &mut Conn, run_id: AgentRunId) -> shared_errors::Result<()> {
        conn.runtime.block_on(conn.store.consume_agent_run_unread_output(run_id))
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
                        ADMISSION_OUTPUT_CAPACITY,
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
fn isolated_authors_share_repository_without_bypassing_other_admission_limits() {
    fn admit(
        connection: &mut Conn,
        record: &AgentRunRecord,
        capacity: usize,
    ) -> shared_errors::Result<AgentRun> {
        let (mut preparing, mut step) =
            advance(record, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
        preparing.run.attempt = RunAttempt::new(record.run.attempt.value() + 1);
        preparing.lease_id = Some(ADMISSION_LEASE.to_owned());
        preparing.lease_fence = Some(ADMISSION_FENCE);
        preparing.owner_instance_id = Some(ADMISSION_OWNER.to_owned());
        step.attempt = preparing.run.attempt;
        AgentRunRepository::transition_admitting(
            connection,
            record.run.run_id,
            record.run.revision,
            &preparing,
            &step,
            capacity,
            ADMISSION_OUTPUT_CAPACITY,
        )
    }

    assert!(!AUTHOR_ADMISSION_CASES.is_empty());
    for (first_kind, second_kind, capacity, second_admitted) in AUTHOR_ADMISSION_CASES {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        let mut first = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
        first.run.kind = first_kind;
        first.run.required_isolation = IsolationClass::MicroVm;
        first.run.run_group_id =
            RunGroupId::new(first.run.run_id.to_hex()).expect("first run group");
        let mut second =
            record(SECOND_MIGRATION_RUN_SEED, REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
        second.run.kind = second_kind;
        second.run.required_isolation = IsolationClass::MicroVm;
        second.run.run_group_id =
            RunGroupId::new(second.run.run_id.to_hex()).expect("second run group");
        AgentRunRepository::insert(&mut connection, &first).expect("first queued run");
        AgentRunRepository::insert(&mut connection, &second).expect("second queued run");
        assert_eq!(
            admit(&mut connection, &first, capacity).expect("first admission").state,
            RunState::Preparing
        );
        let result = admit(&mut connection, &second, capacity);
        if second_admitted {
            assert_eq!(result.expect("concurrent author admission").state, RunState::Preparing);
        } else {
            assert!(matches!(result, Err(Error::AgentRun { reason: AgentRunError::Capacity })));
            assert_eq!(
                AgentRunRepository::get(&mut connection, second.run.run_id)
                    .expect("queued contender")
                    .run
                    .state,
                RunState::Queued
            );
        }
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
            ADMISSION_OUTPUT_CAPACITY,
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
        ADMISSION_OUTPUT_CAPACITY,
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
const RETIRED_DELIVERY_COUNT: i64 = 3;

#[test]
fn session_retirement_resolves_queued_deliveries_and_preserves_history() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = run.run.run_id;
    runtime.block_on(store.insert_agent_run(run.clone())).expect("insert");
    let (preparing, step) =
        advance(&run, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    runtime
        .block_on(store.transition_agent_run(run_id, run.run.revision, preparing.clone(), step))
        .expect("prepare");
    let (running, step) = advance(
        &preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    runtime
        .block_on(store.transition_agent_run(run_id, preparing.run.revision, running.clone(), step))
        .expect("run");
    let (mut waiting, step) = advance(
        &running,
        RunState::WaitingForAccount,
        RunStepKind::Reconcile,
        WAITING_STEP_SEQUENCE,
    );
    waiting.run.waiting_reset_at_ms = Some(WAITING_RESET_AT_MS);
    waiting.resume_session_id =
        Some(CliSessionId::new(RESUME_SESSION_ID.to_owned()).expect("session"));
    runtime
        .block_on(store.transition_agent_run(run_id, running.run.revision, waiting, step))
        .expect("wait");
    let stored = runtime.block_on(store.get_agent_run(run_id)).expect("reopen waiting run");
    assert_eq!(stored.run.state, RunState::WaitingForAccount);
    assert_eq!(stored.run.waiting_reset_at_ms, Some(WAITING_RESET_AT_MS));
    assert_eq!(
        stored.resume_session_id.as_ref().map(CliSessionId::as_str),
        Some(RESUME_SESSION_ID)
    );
    let seed = BusFixture::open(directory.path()).expect("bus fixture");
    let run_hex = run_id.to_hex();
    let sessions = || -> Vec<StoredBusPrincipal> {
        seed.principals()
            .expect("principal population")
            .into_iter()
            .filter(|principal| {
                principal.run_id.as_deref() == Some(run_hex.as_str())
                    && principal.kind == AGENT_SESSION_KIND
            })
            .collect()
    };
    let active: Vec<StoredBusPrincipal> = sessions()
        .into_iter()
        .filter(|principal| {
            principal.session_id.as_deref() == Some(RESUME_SESSION_ID)
                && principal.retired_at_ms.is_none()
        })
        .collect();
    assert_eq!(active.len(), 1);
    let session_id = active[0].id.clone();
    let accepting = seed
        .mailboxes()
        .expect("mailbox population")
        .into_iter()
        .filter(|mailbox| mailbox.principal_id == session_id && mailbox.mode == "accept")
        .count();
    assert_eq!(accepting, 1);
    seed.put_thread(&StoredBusThread::note("retirement-thread", 1)).expect("retirement thread");
    for state in ["pending", "held", "leased"] {
        let id = format!("retirement-{state}");
        let seq = seed
            .append_message(StoredBusMessage {
                seq: 0,
                id: id.clone(),
                thread_id: "retirement-thread".to_owned(),
                sender_id: session_id.clone(),
                provenance: "agent".to_owned(),
                kind: "note".to_owned(),
                body: "body".to_owned(),
                body_digest: "digest".to_owned(),
                idempotency_key: id.clone(),
                parent_message_id: None,
                hop_count: 0,
                sent_at_ms: 1,
            })
            .expect("retirement message");
        let leased = state == "leased";
        seed.put_delivery(StoredBusDeliveryRow {
            id: format!("delivery-{state}"),
            message_id: id,
            message_seq: seq,
            recipient_id: session_id.clone(),
            state: state.to_owned(),
            attempts: 0,
            claim_generation: 0,
            lease_owner: leased.then(|| "owner".to_owned()),
            lease_fence: leased.then_some(1),
            claimed_at_ms: leased.then_some(WAITING_RESET_AT_MS),
            leased_until_ms: leased.then_some(WAITING_RESET_AT_MS),
            acked_at_ms: None,
            refusal_reason: None,
        })
        .expect("queued session delivery");
    }
    let queued = seed
        .deliveries()
        .expect("queued delivery population")
        .into_iter()
        .filter(|delivery| {
            delivery.recipient_id == session_id
                && ["pending", "held", "leased"].contains(&delivery.state.as_str())
        })
        .count();
    assert_eq!(queued as i64, RETIRED_DELIVERY_COUNT);
    let (mut failed, step) =
        advance(&stored, RunState::Failed, RunStepKind::Reconcile, WAITING_STEP_SEQUENCE + 1);
    failed.resume_session_id = None;
    failed.run.waiting_reset_at_ms = None;
    failed.run.failure = Some(RunFailure::Persistence);
    runtime
        .block_on(store.transition_agent_run(run_id, stored.run.revision, failed, step))
        .expect("retire session");
    let retired = sessions().into_iter().filter(|p| p.retired_at_ms.is_some()).count();
    assert_eq!(retired, 1);
    let resolved = seed
        .deliveries()
        .expect("retained terminal receipts")
        .into_iter()
        .filter(|delivery| {
            delivery.recipient_id == session_id
                && delivery.state == "refused"
                && delivery.refusal_reason.as_deref() == Some("recipient_retired")
                && delivery.lease_owner.is_none()
                && delivery.lease_fence.is_none()
                && delivery.claimed_at_ms.is_none()
                && delivery.leased_until_ms.is_none()
        })
        .count();
    assert_eq!(resolved as i64, RETIRED_DELIVERY_COUNT);
    let history = seed
        .messages()
        .expect("message history")
        .into_iter()
        .filter(|message| message.id.starts_with("retirement-"))
        .count();
    assert_eq!(history as i64, RETIRED_DELIVERY_COUNT);
}

#[test]
fn pending_idle_wake_includes_only_the_current_session_inbox() {
    let directory = scratch();
    let seed = BusFixture::open(directory.path()).expect("bus fixture");
    let idle = |session: &str| StoredAgentRun {
        state: "idle".to_owned(),
        repository_id: "repo".to_owned(),
        ..StoredAgentRun::running(SESSION_WAKE_RUN_ID, "owner", 1, Some(session))
    };
    seed.put_run(&idle("session-one")).expect("idle run");
    seed.put_principals(&[
        StoredBusPrincipal::agent_run(SESSION_WAKE_RUN_ID, None, 1),
        StoredBusPrincipal::agent_session(
            "current-session",
            SESSION_WAKE_RUN_ID,
            "session-one",
            None,
            1,
        ),
    ])
    .expect("session principals");
    seed.put_thread(&StoredBusThread::note("wake-thread", 1)).expect("wake thread");
    let seq = seed
        .append_message(StoredBusMessage {
            seq: 0,
            id: "wake-message".to_owned(),
            thread_id: "wake-thread".to_owned(),
            sender_id: SESSION_WAKE_RUN_ID.to_owned(),
            provenance: "agent".to_owned(),
            kind: "note".to_owned(),
            body: "wake".to_owned(),
            body_digest: "digest".to_owned(),
            idempotency_key: "wake-key".to_owned(),
            parent_message_id: None,
            hop_count: 0,
            sent_at_ms: 1,
        })
        .expect("wake message");
    seed.put_delivery(StoredBusDeliveryRow {
        id: SESSION_WAKE_DELIVERY_ID.to_owned(),
        message_id: "wake-message".to_owned(),
        message_seq: seq,
        recipient_id: "current-session".to_owned(),
        state: "pending".to_owned(),
        attempts: 0,
        claim_generation: 0,
        lease_owner: None,
        lease_fence: None,
        claimed_at_ms: None,
        leased_until_ms: None,
        acked_at_ms: None,
        refusal_reason: None,
    })
    .expect("session delivery population");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let run_id = AgentRunId::try_from(SESSION_WAKE_RUN_ID.to_owned()).expect("run id");
    let pending =
        runtime.block_on(store.pending_agent_run_inbox_wake(run_id, 0)).expect("pending wake");
    assert_eq!(pending.as_deref(), Some(SESSION_WAKE_DELIVERY_ID));
    let bus = store.bus().expect("GUI bus capability");
    let pending_signal = runtime
        .block_on(bus.pending_bus_delivery_sequences(SESSION_WAKE_RUN_ID.to_owned()))
        .expect("pending signal");
    assert!(!pending_signal.is_empty());
    seed.put_run(&idle("session-two")).expect("replace session");
    let stale =
        runtime.block_on(store.pending_agent_run_inbox_wake(run_id, 0)).expect("stale wake");
    assert!(stale.is_none());
    let stale_signal = runtime
        .block_on(bus.pending_bus_delivery_sequences(SESSION_WAKE_RUN_ID.to_owned()))
        .expect("stale signal");
    assert!(stale_signal.is_empty());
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
            required_isolation: IsolationClass::DirectProcess,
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

#[tokio::test]
async fn failed_run_event_replays_the_typed_output_cause() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = initial.run.run_id;
    store.insert_agent_run(initial.clone()).await.expect("insert run");
    let (mut failed, mut step) =
        advance(&initial, RunState::Failed, RunStepKind::Reconcile, FIRST_TRANSITION_SEQUENCE);
    let failure = RunFailure::OutputInvalid {
        cause: Box::new(AgentRunOutputInvalidCause::CliRecordTooLarge),
    };
    failed.run.failure = Some(failure.clone());
    step.failure = Some(failure.clone());
    step.state = RunStepState::Failed;
    store
        .transition_agent_run(run_id, initial.run.revision, failed, step)
        .await
        .expect("failed transition");
    let stored = store.get_agent_run(run_id).await.expect("stored failed run");
    assert_eq!(stored.run.failure, Some(failure.clone()));
    let detail = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("failed run detail");
    assert_eq!(detail.steps.len(), 2);
    assert_eq!(detail.steps[1].failure, Some(failure.clone()));
    let events = store
        .agent_run_events_since(REPOSITORY.to_owned(), 0, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("replayed events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].state, RunState::Failed);
    assert_eq!(events[1].failure, Some(failure));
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
fn queued_runs_follow_latest_queue_transition_after_pause_and_retry() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut paused = record(REQUEUE_ORDER_SEEDS[0], REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &paused).expect("insert paused candidate");
    for (state, kind) in [
        (RunState::Preparing, RunStepKind::Admission),
        (RunState::Running, RunStepKind::RunnerStart),
        (RunState::Pausing, RunStepKind::Pause),
        (RunState::Paused, RunStepKind::Pause),
    ] {
        let (next, step) =
            advance(&paused, state, kind, paused.run.revision + FIRST_TRANSITION_SEQUENCE);
        AgentRunRepository::transition(
            &mut connection,
            paused.run.run_id,
            paused.run.revision,
            &next,
            &step,
        )
        .expect("pause run");
        paused = next;
    }

    let retried = record(REQUEUE_ORDER_SEEDS[1], REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &retried).expect("insert retry candidate");
    let (blocked, step) = advance(
        &retried,
        RunState::RecoveryBlocked,
        RunStepKind::Reconcile,
        FIRST_TRANSITION_SEQUENCE,
    );
    AgentRunRepository::transition(
        &mut connection,
        retried.run.run_id,
        retried.run.revision,
        &blocked,
        &step,
    )
    .expect("block retry candidate");

    let waiting = record(REQUEUE_ORDER_SEEDS[2], REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &waiting).expect("insert waiting run");

    for current in [&paused, &blocked] {
        let (mut next, mut step) = advance(
            current,
            RunState::Queued,
            RunStepKind::Reconcile,
            current.run.revision + FIRST_TRANSITION_SEQUENCE,
        );
        next.run.attempt = RunAttempt::new(current.run.attempt.value() + 1);
        step.attempt = next.run.attempt;
        AgentRunRepository::transition(
            &mut connection,
            current.run.run_id,
            current.run.revision,
            &next,
            &step,
        )
        .expect("requeue run");
    }

    let (still_waiting, step) =
        advance(&waiting, RunState::Queued, RunStepKind::Reconcile, FIRST_TRANSITION_SEQUENCE);
    AgentRunRepository::transition(
        &mut connection,
        waiting.run.run_id,
        waiting.run.revision,
        &still_waiting,
        &step,
    )
    .expect("retain waiting run");

    let queued = AgentRunRepository::list_queued_in_admission_order(&mut connection)
        .expect("queued transition order");
    assert_eq!(queued.len(), REQUEUE_ORDER_SEEDS.len());
    let actual = queued.iter().map(|record| record.run.run_id).collect::<Vec<_>>();
    let expected = [waiting.run.run_id, paused.run.run_id, retried.run.run_id];
    assert_eq!(actual, expected);
}

#[test]
fn history_replay_deduplicates_run_sequence() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(37, REPOSITORY, 10);
    AgentRunRepository::insert(&mut connection, &initial).expect("insert run");
    let (next, step) = advance(&initial, RunState::Preparing, RunStepKind::Admission, 2);
    AgentRunRepository::transition(&mut connection, initial.run.run_id, 0, &next, &step)
        .expect("first event");
    let duplicate =
        AgentRunRepository::transition(&mut connection, initial.run.run_id, 0, &next, &step);
    assert!(matches!(
        duplicate,
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));
    let steps = AgentRunRepository::steps_since(
        &mut connection,
        initial.run.run_id,
        Some(0),
        HISTORY_PAGE_LIMIT,
    )
    .expect("durable steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps.iter().filter(|step| step.sequence == 2).count(), 1);
}

#[test]
fn guest_exit_code_failure_survives_run_and_step_store_round_trip() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut initial = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    initial.run.required_isolation = IsolationClass::MicroVm;
    AgentRunRepository::insert(&mut connection, &initial).expect("insert run");
    let (preparing, admission) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        initial.run.revision,
        &preparing,
        &admission,
    )
    .expect("prepare run");
    let (mut running, started) = advance(
        &preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    running.run.actual_isolation = Some(IsolationClass::MicroVm);
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        preparing.run.revision,
        &running,
        &started,
    )
    .expect("start guest");
    let (mut failed, mut exit) =
        advance(&running, RunState::Failed, RunStepKind::GuestExit, HISTORY_EGRESS_DENIAL_SEQUENCE);
    let failure = RunFailure::RunnerExitCode { code: GUEST_FAILURE_EXIT_CODE };
    failed.run.failure = Some(failure.clone());
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    exit.state = RunStepState::Failed;
    exit.failure = Some(failure.clone());
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        running.run.revision,
        &failed,
        &exit,
    )
    .expect("record failed guest exit");
    drop(connection);
    let mut reopened = open_in(directory.path());
    let stored =
        AgentRunRepository::get(&mut reopened, initial.run.run_id).expect("stored failure");
    assert_eq!(stored.run, failed.run);
    let steps = AgentRunRepository::steps_since(
        &mut reopened,
        initial.run.run_id,
        Some(0),
        HISTORY_PAGE_LIMIT,
    )
    .expect("stored steps");
    assert!(!steps.is_empty());
    let last = steps.last().expect("guest exit step");
    assert_eq!(last.kind, RunStepKind::GuestExit);
    assert_eq!(last.run_state, RunState::Failed);
    assert_eq!(last.failure.as_ref(), Some(&failure));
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

#[tokio::test]
async fn egress_denial_ledger_is_bounded_when_artifacts_are_full() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(ARTIFACT_OWNER_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = initial.run.run_id;
    store.insert_agent_run(initial.clone()).await.expect("run");
    let (preparing, admission) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    store
        .transition_agent_run(run_id, initial.run.revision, preparing.clone(), admission)
        .await
        .expect("preparing");
    let (running, started) = advance(
        &preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    store
        .transition_agent_run(run_id, preparing.run.revision, running.clone(), started)
        .await
        .expect("running");

    let capacity = usize::try_from(AGENT_ARTIFACTS_PER_RUN_MAX).expect("artifact capacity");
    assert!(capacity >= AGENT_RUN_PAGE_LIMIT as usize);
    let mut regular = Vec::with_capacity(capacity);
    for index in 0..capacity {
        let kind = if index == 0 { HISTORY_OUTPUT_KIND } else { "log" };
        regular.push(
            store
                .write_agent_artifact(
                    directory.path(),
                    run_id,
                    None,
                    kind.to_owned(),
                    HISTORY_ARTIFACT_BYTES.to_vec(),
                    running.run.updated_at_ms + index as i64,
                )
                .await
                .expect("regular artifact"),
        );
    }
    assert_eq!(regular.len(), capacity);
    let overflow = store
        .write_agent_artifact(
            directory.path(),
            run_id,
            None,
            "log".to_owned(),
            HISTORY_ARTIFACT_BYTES.to_vec(),
            running.run.updated_at_ms,
        )
        .await;
    assert!(matches!(
        overflow,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::ArtifactCapacity })
    ));

    let (execution, execution_step) = advance(
        &running,
        RunState::Running,
        RunStepKind::Execution,
        HISTORY_EGRESS_DENIAL_SEQUENCE,
    );
    let execution_overflow = store
        .write_agent_artifact_with_transition(
            directory.path(),
            run_id,
            running.run.revision,
            execution,
            execution_step,
            AgentArtifactWriteInput {
                kind: "log".to_owned(),
                bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                created_at_ms: running.run.updated_at_ms,
            },
        )
        .await;
    assert!(matches!(
        execution_overflow,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::ArtifactCapacity })
    ));
    assert_eq!(store.get_agent_run(run_id).await.expect("unchanged run"), running);

    let (next, step) = advance(
        &running,
        RunState::Running,
        RunStepKind::EgressDenied,
        HISTORY_EGRESS_DENIAL_SEQUENCE,
    );
    store
        .record_agent_egress_denial(
            run_id,
            running.run.revision,
            next.clone(),
            step.clone(),
            AgentEgressDenialRecordInput {
                host: HISTORY_EGRESS_DENIAL_HOST.to_owned(),
                port: Some(EGRESS_HTTPS_PORT),
                reason: EgressDenyReason::HostNotAllowed,
                seen_at_ms: next.run.updated_at_ms,
            },
        )
        .await
        .expect("denial survives regular capacity");
    assert_eq!(store.get_agent_run(run_id).await.expect("advanced run"), next);
    let denial_capacity =
        usize::try_from(AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX).expect("denial capacity");
    assert!(denial_capacity > 1);
    let mut current = next;
    for index in 1..denial_capacity {
        let (following, following_step) = advance(
            &current,
            RunState::Running,
            RunStepKind::EgressDenied,
            HISTORY_EGRESS_DENIAL_SEQUENCE + index as u64,
        );
        let host = if index == HISTORY_REASON_VARIANT_INDEX || index == HISTORY_PORT_VARIANT_INDEX {
            HISTORY_EGRESS_DENIAL_HOST.to_owned()
        } else {
            format!("blocked-{index}.example.test")
        };
        let port = if index == HISTORY_PORT_VARIANT_INDEX { None } else { Some(EGRESS_HTTPS_PORT) };
        let reason = if index == HISTORY_REASON_VARIANT_INDEX {
            EgressDenyReason::AddressForbidden
        } else {
            EgressDenyReason::HostNotAllowed
        };
        store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                following.clone(),
                following_step,
                AgentEgressDenialRecordInput {
                    host,
                    port,
                    reason,
                    seen_at_ms: following.run.updated_at_ms,
                },
            )
            .await
            .expect("distinct denial");
        current = following;
    }
    for index in 0..2 {
        let (following, following_step) = advance(
            &current,
            RunState::Running,
            RunStepKind::EgressDenied,
            HISTORY_EGRESS_DENIAL_SEQUENCE + denial_capacity as u64 + index,
        );
        store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                following.clone(),
                following_step,
                AgentEgressDenialRecordInput {
                    host: format!("overflow-{index}.example.test"),
                    port: Some(EGRESS_HTTPS_PORT),
                    reason: EgressDenyReason::HostNotAllowed,
                    seen_at_ms: following.run.updated_at_ms,
                },
            )
            .await
            .expect("overflow denial");
        current = following;
    }
    let (coalesced, coalesced_step) = advance(
        &current,
        RunState::Running,
        RunStepKind::EgressDenied,
        HISTORY_EGRESS_DENIAL_SEQUENCE + denial_capacity as u64 + 2,
    );
    store
        .record_agent_egress_denial(
            run_id,
            current.run.revision,
            coalesced.clone(),
            coalesced_step,
            AgentEgressDenialRecordInput {
                host: HISTORY_EGRESS_DENIAL_HOST.to_owned(),
                port: Some(EGRESS_HTTPS_PORT),
                reason: EgressDenyReason::HostNotAllowed,
                seen_at_ms: coalesced.run.updated_at_ms,
            },
        )
        .await
        .expect("coalesced denial");
    current = coalesced;
    let detail = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("bounded history");
    assert!(!detail.artifacts.is_empty());
    assert_eq!(detail.artifacts.len(), regular.len());
    assert!(!detail.egress_denials.is_empty());
    assert_eq!(detail.egress_denials.len(), denial_capacity);
    assert_eq!(detail.egress_denial_overflow, 2);
    let first = detail
        .egress_denials
        .iter()
        .find(|denial| denial.host == HISTORY_EGRESS_DENIAL_HOST)
        .expect("coalesced key");
    assert_eq!(first.port, Some(EGRESS_HTTPS_PORT));
    assert_eq!(first.reason, EgressDenyReason::HostNotAllowed);
    assert_eq!(first.count, 2);
    assert_eq!(
        detail
            .egress_denials
            .iter()
            .filter(|denial| denial.host == HISTORY_EGRESS_DENIAL_HOST)
            .count(),
        3
    );
    assert_eq!(first.first_seen_at_ms, step.started_at_ms);
    assert_eq!(first.last_seen_at_ms, current.run.updated_at_ms);
    assert_eq!(detail.run, current.run);
    assert!(!detail.steps.is_empty());
    assert_eq!(
        detail.steps.iter().filter(|entry| entry.kind == RunStepKind::EgressDenied).count(),
        denial_capacity + 3
    );
    store.close().await.expect("close owner");
    let reopened = store::open_app_sql_store(directory.path()).expect("reopened store");
    let persisted = reopened
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("persisted denial ledger");
    assert!(!persisted.egress_denials.is_empty());
    assert_eq!(persisted.egress_denials, detail.egress_denials);
    assert_eq!(persisted.egress_denial_overflow, detail.egress_denial_overflow);
    let (mut failed, failure_step) = advance(
        &current,
        RunState::Failed,
        RunStepKind::Execution,
        HISTORY_EGRESS_DENIAL_SEQUENCE + denial_capacity as u64 + 3,
    );
    failed.run.failure = Some(RunFailure::RunnerLost);
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    reopened
        .write_agent_failure_artifacts_with_transition(
            directory.path(),
            run_id,
            current.run.revision,
            failed.clone(),
            failure_step,
            vec![AgentArtifactWriteInput {
                kind: HISTORY_SERIAL_KIND.to_owned(),
                bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                created_at_ms: failed.run.updated_at_ms,
            }],
        )
        .await
        .expect("failure advances at artifact capacity");
    assert_eq!(reopened.get_agent_run(run_id).await.expect("terminal failure"), failed);
    let mut terminal_detail = reopened
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("terminal detail at artifact capacity");
    assert_eq!(terminal_detail.artifacts.len(), regular.len());
    let cursor = terminal_detail.next_artifact_id.take().expect("failure artifact cursor");
    let overflow = reopened
        .get_agent_run_detail(run_id, None, Some(cursor), AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("failure artifact overflow page");
    assert!(overflow.next_artifact_id.is_none());
    terminal_detail.artifacts.extend(overflow.artifacts);
    assert_eq!(terminal_detail.artifacts.len(), regular.len() + 1);
    let serial_artifacts: Vec<_> = terminal_detail
        .artifacts
        .iter()
        .filter(|artifact| artifact.kind == HISTORY_SERIAL_KIND)
        .collect();
    assert!(!terminal_detail.artifacts.is_empty());
    assert_eq!(serial_artifacts.len(), 1);
    for artifact in &regular {
        assert!(terminal_detail.artifacts.iter().any(|entry| entry.id == artifact.id));
        let stored = reopened
            .read_agent_artifact_chunk(
                directory.path(),
                artifact.id.clone(),
                0,
                HISTORY_ARTIFACT_BYTES.len() as u32,
            )
            .await
            .expect("regular artifact remains readable");
        assert_eq!(stored.bytes, HISTORY_ARTIFACT_BYTES);
    }
    let oldest_output_id = &regular.first().expect("oldest output artifact").id;
    assert!(terminal_detail.artifacts.iter().any(|artifact| &artifact.id == oldest_output_id));
    let output = reopened
        .read_agent_artifact_chunk(
            directory.path(),
            oldest_output_id.clone(),
            0,
            HISTORY_ARTIFACT_BYTES.len() as u32,
        )
        .await
        .expect("oldest output remains readable");
    assert_eq!(output.bytes, HISTORY_ARTIFACT_BYTES);
    let serial = reopened
        .read_agent_artifact_chunk(
            directory.path(),
            serial_artifacts[0].id.clone(),
            0,
            HISTORY_ARTIFACT_BYTES.len() as u32,
        )
        .await
        .expect("serial artifact at capacity");
    assert_eq!(serial.bytes, HISTORY_ARTIFACT_BYTES);
}

#[tokio::test]
async fn terminal_failure_survives_full_output_artifact_capacity() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(ARTIFACT_OWNER_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = initial.run.run_id;
    store.insert_agent_run(initial.clone()).await.expect("run");
    let (preparing, admission) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    store
        .transition_agent_run(run_id, initial.run.revision, preparing.clone(), admission)
        .await
        .expect("preparing");
    let (running, started) = advance(
        &preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    store
        .transition_agent_run(run_id, preparing.run.revision, running.clone(), started)
        .await
        .expect("running");
    let capacity = usize::try_from(AGENT_ARTIFACTS_PER_RUN_MAX).expect("artifact capacity");
    assert!(capacity >= AGENT_RUN_PAGE_LIMIT as usize);
    let mut output_ids = Vec::with_capacity(capacity);
    for index in 0..capacity {
        let artifact = store
            .write_agent_artifact(
                directory.path(),
                run_id,
                None,
                HISTORY_OUTPUT_KIND.to_owned(),
                HISTORY_ARTIFACT_BYTES.to_vec(),
                HISTORY_OUTPUT_TIMESTAMP_BASE + index as i64,
            )
            .await
            .expect("protected output artifact");
        output_ids.push(artifact.id);
    }
    assert_eq!(output_ids.len(), capacity);
    let (mut failed, step) =
        advance(&running, RunState::Failed, RunStepKind::Execution, HISTORY_EGRESS_DENIAL_SEQUENCE);
    failed.run.failure = Some(RunFailure::RunnerLost);
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    store
        .write_agent_failure_artifacts_with_transition(
            directory.path(),
            run_id,
            running.run.revision,
            failed.clone(),
            step,
            vec![
                AgentArtifactWriteInput {
                    kind: HISTORY_OUTPUT_KIND.to_owned(),
                    bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                    created_at_ms: failed.run.updated_at_ms,
                },
                AgentArtifactWriteInput {
                    kind: HISTORY_STDERR_KIND.to_owned(),
                    bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                    created_at_ms: failed.run.updated_at_ms,
                },
                AgentArtifactWriteInput {
                    kind: HISTORY_SERIAL_KIND.to_owned(),
                    bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                    created_at_ms: failed.run.updated_at_ms,
                },
            ],
        )
        .await
        .expect("failure transition at protected capacity");
    assert_eq!(store.get_agent_run(run_id).await.expect("terminal run"), failed);
    let mut detail = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("protected artifact detail");
    assert_eq!(detail.artifacts.len(), capacity);
    let cursor = detail.next_artifact_id.take().expect("protected artifact cursor");
    let next = store
        .get_agent_run_detail(run_id, None, Some(cursor), AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("protected artifact overflow page");
    assert!(next.next_artifact_id.is_none());
    detail.artifacts.extend(next.artifacts);
    assert_eq!(detail.artifacts.len(), capacity + 3);
    assert_eq!(
        detail.artifacts.iter().filter(|artifact| artifact.kind == HISTORY_OUTPUT_KIND).count(),
        output_ids.len() + 1
    );
    let failed_output = detail
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == HISTORY_OUTPUT_KIND && !output_ids.contains(&artifact.id))
        .expect("failed output in terminal transition");
    assert_eq!(failed_output.step_sequence, Some(HISTORY_EGRESS_DENIAL_SEQUENCE));
    assert_eq!(
        detail.artifacts.iter().filter(|artifact| artifact.kind == HISTORY_SERIAL_KIND).count(),
        1
    );
    assert_eq!(
        detail.artifacts.iter().filter(|artifact| artifact.kind == HISTORY_STDERR_KIND).count(),
        1
    );
    for id in &output_ids {
        assert!(detail.artifacts.iter().any(|artifact| &artifact.id == id));
    }
    let oldest = store
        .read_agent_artifact_chunk(
            directory.path(),
            output_ids.first().expect("oldest output").clone(),
            0,
            HISTORY_ARTIFACT_BYTES.len() as u32,
        )
        .await
        .expect("oldest output remains readable");
    assert_eq!(oldest.bytes, HISTORY_ARTIFACT_BYTES);
    let serial_id = detail
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == HISTORY_SERIAL_KIND)
        .expect("serial artifact")
        .id
        .clone();
    let serial = store
        .read_agent_artifact_chunk(
            directory.path(),
            serial_id,
            0,
            HISTORY_ARTIFACT_BYTES.len() as u32,
        )
        .await
        .expect("serial remains readable");
    assert_eq!(serial.bytes, HISTORY_ARTIFACT_BYTES);
    let artifact_files_before = std::fs::read_dir(directory.path().join("agent-artifacts"))
        .expect("artifact directory")
        .count();
    assert_eq!(artifact_files_before, capacity + 3);
    let (retry, retry_step) =
        advance(&running, RunState::Failed, RunStepKind::Execution, HISTORY_EGRESS_DENIAL_SEQUENCE);
    let rejected = store
        .write_agent_failure_artifacts_with_transition(
            directory.path(),
            run_id,
            running.run.revision,
            retry,
            retry_step,
            vec![
                AgentArtifactWriteInput {
                    kind: HISTORY_STDERR_KIND.to_owned(),
                    bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                    created_at_ms: failed.run.updated_at_ms,
                },
                AgentArtifactWriteInput {
                    kind: HISTORY_SERIAL_KIND.to_owned(),
                    bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                    created_at_ms: failed.run.updated_at_ms,
                },
            ],
        )
        .await;
    assert!(matches!(
        rejected,
        Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
    ));
    assert_eq!(store.get_agent_run(run_id).await.expect("failed run remains"), failed);
    let artifact_files_after = std::fs::read_dir(directory.path().join("agent-artifacts"))
        .expect("artifact directory")
        .count();
    assert_eq!(artifact_files_after, artifact_files_before);
}

#[tokio::test]
async fn history_inputs_reject_invalid_metadata_without_advancing_run() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(ARTIFACT_OWNER_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = initial.run.run_id;
    store.insert_agent_run(initial.clone()).await.expect("run");
    let (preparing, admission) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    store
        .transition_agent_run(run_id, initial.run.revision, preparing.clone(), admission)
        .await
        .expect("preparing");
    let (running, started) = advance(
        &preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    store
        .transition_agent_run(run_id, preparing.run.revision, running.clone(), started)
        .await
        .expect("running");
    let baseline = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("baseline");
    assert!(baseline.steps.len() >= 2);
    let (next, step) = advance(
        &running,
        RunState::Running,
        RunStepKind::EgressDenied,
        HISTORY_EGRESS_DENIAL_SEQUENCE,
    );
    let denial = store
        .record_agent_egress_denial(
            run_id,
            running.run.revision,
            next,
            step,
            AgentEgressDenialRecordInput {
                host: HISTORY_EGRESS_DENIAL_HOST.to_owned(),
                port: Some(EGRESS_HTTPS_PORT),
                reason: EgressDenyReason::HostNotAllowed,
                seen_at_ms: INVALID_HISTORY_TIMESTAMP_MS,
            },
        )
        .await;
    assert!(matches!(
        denial,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest })
    ));
    let (next, step) = advance(
        &running,
        RunState::Running,
        RunStepKind::Execution,
        HISTORY_EGRESS_DENIAL_SEQUENCE,
    );
    let artifact = store
        .write_agent_artifact_with_transition(
            directory.path(),
            run_id,
            running.run.revision,
            next,
            step,
            AgentArtifactWriteInput {
                kind: String::new(),
                bytes: HISTORY_ARTIFACT_BYTES.to_vec(),
                created_at_ms: running.run.updated_at_ms,
            },
        )
        .await;
    assert!(matches!(
        artifact,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest })
    ));
    let after = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("unchanged history");
    assert_eq!(after, baseline);
}

#[tokio::test]
async fn each_coalesced_and_overflow_egress_denial_advances_run_revision() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let initial = record(ARTIFACT_OWNER_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = initial.run.run_id;
    store.insert_agent_run(initial.clone()).await.expect("run");
    let (preparing, admission) =
        advance(&initial, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    store
        .transition_agent_run(run_id, initial.run.revision, preparing.clone(), admission)
        .await
        .expect("preparing");
    let (running, started) = advance(
        &preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    store
        .transition_agent_run(run_id, preparing.run.revision, running.clone(), started)
        .await
        .expect("running");

    let denial_capacity =
        usize::try_from(AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX).expect("denial capacity");
    assert!(denial_capacity > 0);
    let mut current = running;
    let mut sequence = HISTORY_EGRESS_DENIAL_SEQUENCE;
    for index in 0..denial_capacity {
        let (next, step) =
            advance(&current, RunState::Running, RunStepKind::EgressDenied, sequence);
        let host = if index == 0 {
            HISTORY_EGRESS_DENIAL_HOST.to_owned()
        } else {
            format!("blocked-{index}.example.test")
        };
        store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                next.clone(),
                step,
                AgentEgressDenialRecordInput {
                    host,
                    port: Some(EGRESS_HTTPS_PORT),
                    reason: EgressDenyReason::HostNotAllowed,
                    seen_at_ms: next.run.updated_at_ms,
                },
            )
            .await
            .expect("distinct denial");
        current = next;
        sequence += 1;
    }
    let baseline = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("baseline history");
    assert_eq!(baseline.egress_denials.len(), denial_capacity);
    assert!(baseline.steps.len() >= denial_capacity);
    let baseline_event_sequence = baseline.steps.last().expect("last baseline step").event_sequence;

    let repeat_at = current.run.updated_at_ms + 1;
    let (repeated, repeated_step) = denial_transition_at(&current, sequence, repeat_at);
    store
        .record_agent_egress_denial(
            run_id,
            current.run.revision,
            repeated.clone(),
            repeated_step,
            AgentEgressDenialRecordInput {
                host: HISTORY_EGRESS_DENIAL_HOST.to_owned(),
                port: Some(EGRESS_HTTPS_PORT),
                reason: EgressDenyReason::HostNotAllowed,
                seen_at_ms: repeat_at,
            },
        )
        .await
        .expect("coalesced denial refresh");
    let refreshed = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("refreshed history");
    assert_eq!(refreshed.run.revision, repeated.run.revision);
    assert_eq!(refreshed.steps.len(), baseline.steps.len() + 1);
    assert!(!refreshed.egress_denials.is_empty());
    assert_eq!(refreshed.egress_denials[0].count, 2);
    current = repeated;
    sequence += 1;

    for offset in 1..=EGRESS_DENIAL_FLOOD_COUNT {
        let seen_at_ms = repeat_at + offset;
        let (next, step) = denial_transition_at(&current, sequence, seen_at_ms);
        store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                next.clone(),
                step,
                AgentEgressDenialRecordInput {
                    host: HISTORY_EGRESS_DENIAL_HOST.to_owned(),
                    port: Some(EGRESS_HTTPS_PORT),
                    reason: EgressDenyReason::HostNotAllowed,
                    seen_at_ms,
                },
            )
            .await
            .expect("coalesced denial flood");
        let revision = store.get_agent_run(run_id).await.expect("repeated revision").run.revision;
        assert_eq!(revision, next.run.revision);
        current = next;
        sequence += 1;
    }
    let flooded = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("flooded history");
    assert_eq!(flooded.run.revision, current.run.revision);
    assert_eq!(flooded.steps.len(), refreshed.steps.len() + EGRESS_DENIAL_FLOOD_COUNT as usize);
    assert_eq!(flooded.egress_denials.len(), denial_capacity);
    let repeat_events = store
        .agent_run_events_since(
            REPOSITORY.to_owned(),
            baseline_event_sequence,
            AGENT_RUN_PAGE_LIMIT,
        )
        .await
        .expect("repeat events");
    assert!(!repeat_events.is_empty());
    assert_eq!(repeat_events.len(), 1 + EGRESS_DENIAL_FLOOD_COUNT as usize);
    assert_eq!(repeat_events[0].revision, refreshed.run.revision);
    let first = flooded
        .egress_denials
        .iter()
        .find(|denial| denial.host == HISTORY_EGRESS_DENIAL_HOST)
        .expect("coalesced key");
    assert_eq!(first.count, 2 + EGRESS_DENIAL_FLOOD_COUNT as u64);

    let overflow_at = current.run.updated_at_ms + 1;
    let (overflow, overflow_step) = denial_transition_at(&current, sequence, overflow_at);
    store
        .record_agent_egress_denial(
            run_id,
            current.run.revision,
            overflow.clone(),
            overflow_step,
            AgentEgressDenialRecordInput {
                host: "overflow.example.test".to_owned(),
                port: Some(EGRESS_HTTPS_PORT),
                reason: EgressDenyReason::HostNotAllowed,
                seen_at_ms: overflow_at,
            },
        )
        .await
        .expect("overflow refresh");
    let overflow_detail = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("overflow history");
    assert_eq!(overflow_detail.run.revision, overflow.run.revision);
    assert_eq!(overflow_detail.steps.len(), flooded.steps.len() + 1);
    assert_eq!(overflow_detail.egress_denials.len(), denial_capacity);
    assert_eq!(overflow_detail.egress_denial_overflow, 1);
    current = overflow;
    sequence += 1;

    for offset in 1..=EGRESS_DENIAL_FLOOD_COUNT {
        let seen_at_ms = overflow_at + offset;
        let (next, step) = denial_transition_at(&current, sequence, seen_at_ms);
        store
            .record_agent_egress_denial(
                run_id,
                current.run.revision,
                next.clone(),
                step,
                AgentEgressDenialRecordInput {
                    host: format!("overflow-{offset}.example.test"),
                    port: Some(EGRESS_HTTPS_PORT),
                    reason: EgressDenyReason::HostNotAllowed,
                    seen_at_ms,
                },
            )
            .await
            .expect("overflow flood");
        let revision = store.get_agent_run(run_id).await.expect("overflow revision").run.revision;
        assert_eq!(revision, next.run.revision);
        current = next;
        sequence += 1;
    }
    let final_detail = store
        .get_agent_run_detail(run_id, None, None, AGENT_RUN_PAGE_LIMIT)
        .await
        .expect("final history");
    assert_eq!(final_detail.run.revision, current.run.revision);
    assert_eq!(
        final_detail.steps.len(),
        overflow_detail.steps.len() + EGRESS_DENIAL_FLOOD_COUNT as usize
    );
    assert_eq!(final_detail.egress_denials.len(), denial_capacity);
    assert_eq!(final_detail.egress_denial_overflow, 1 + EGRESS_DENIAL_FLOOD_COUNT as u64);
    let final_events = store
        .agent_run_events_since(
            REPOSITORY.to_owned(),
            baseline_event_sequence,
            AGENT_RUN_PAGE_LIMIT,
        )
        .await
        .expect("refresh events");
    assert!(!final_events.is_empty());
    assert_eq!(final_events.len(), 2 + 2 * EGRESS_DENIAL_FLOOD_COUNT as usize);
    assert_eq!(final_events[0].revision, refreshed.run.revision);
    assert_eq!(final_events.last().expect("last event").revision, current.run.revision);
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
fn artifact_run_id_lookup_returns_owner_and_typed_missing() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let first = record(ARTIFACT_OWNER_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let second = record(ARTIFACT_OTHER_RUN_SEED, OTHER_REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    runtime.block_on(store.insert_agent_run(first.clone())).expect("first run");
    runtime.block_on(store.insert_agent_run(second.clone())).expect("second run");
    let artifact = runtime
        .block_on(store.write_agent_artifact(
            directory.path(),
            first.run.run_id,
            None,
            "log".to_owned(),
            HISTORY_ARTIFACT_BYTES.to_vec(),
            FIRST_MIGRATION_CREATED_AT_MS + 1,
        ))
        .expect("artifact");
    let owner = runtime.block_on(store.agent_artifact_run_id(artifact.id)).expect("artifact owner");
    assert_eq!(owner, first.run.run_id);
    assert_ne!(owner, second.run.run_id);
    let missing = runtime.block_on(store.agent_artifact_run_id("f".repeat(ARTIFACT_ID_HEX_BYTES)));
    assert!(matches!(
        missing,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::ArtifactMissing { .. } })
    ));
    let invalid = runtime.block_on(store.agent_artifact_run_id("invalid".to_owned()));
    assert!(matches!(
        invalid,
        Err(Error::AgentHistory { reason: AgentHistoryRejection::InvalidRequest })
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
    let first = runtime
        .block_on(store.sweep_agent_retention(directory.path(), policy, 40, HISTORY_BATCH_LIMIT))
        .expect("retention sweep");
    assert_eq!(first.removed_runs, HISTORY_BATCH_LIMIT);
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

#[test]
fn orphan_scan_skips_directory_entries_before_the_single_file_batch() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let policy = AgentRetentionPolicy { terminal_run_age_ms: HISTORY_AGE_MS, max_terminal_runs: 1 };
    runtime
        .block_on(store.sweep_agent_retention(
            directory.path(),
            policy,
            100,
            SINGLE_ORPHAN_SCAN_BATCH,
        ))
        .expect("create artifact root");
    let orphan = directory.path().join("agent-artifacts").join("d".repeat(ARTIFACT_ID_HEX_BYTES));
    std::fs::write(&orphan, HISTORY_ARTIFACT_BYTES).expect("orphan fixture");
    runtime
        .block_on(store.sweep_agent_retention(
            directory.path(),
            policy,
            RECOVERY_FUTURE_MS,
            SINGLE_ORPHAN_SCAN_BATCH,
        ))
        .expect("scan first file");
    assert!(!orphan.exists());
}

#[test]
fn orphan_scan_cursor_survives_restart_and_limits_entries_per_sweep() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let root = directory.path().join("agent-artifacts");
    let policy = AgentRetentionPolicy { terminal_run_age_ms: HISTORY_AGE_MS, max_terminal_runs: 1 };
    runtime
        .block_on(store.sweep_agent_retention(
            directory.path(),
            policy,
            UNEXPIRED_ORPHAN_SCAN_MS,
            SINGLE_ORPHAN_SCAN_BATCH,
        ))
        .expect("create artifact root");
    for index in 0..ORPHAN_SCAN_NOISE_ENTRIES {
        std::fs::write(root.join(format!("ignored-{index}")), b"noise").expect("noise");
    }
    let orphan = root.join("e".repeat(ARTIFACT_ID_HEX_BYTES));
    std::fs::write(&orphan, HISTORY_ARTIFACT_BYTES).expect("orphan");
    let entries = std::fs::read_dir(&root)
        .expect("artifact directory")
        .map(|entry| entry.expect("artifact entry").path())
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), ORPHAN_SCAN_NOISE_ENTRIES + 1);
    let first = runtime
        .block_on(store.sweep_agent_retention(
            directory.path(),
            policy,
            UNEXPIRED_ORPHAN_SCAN_MS,
            SINGLE_ORPHAN_SCAN_BATCH,
        ))
        .expect("bounded sweep");
    assert!(first.has_more);
    assert!(orphan.exists());
    let cursor = directory.path().join(".agent-artifact-orphan-scan-cursor");
    assert!(cursor.is_file());
    let first_offset =
        std::fs::read_to_string(&cursor).expect("persisted cursor").parse::<i64>().expect("offset");
    assert!(first_offset > 0);
    let mut offsets = BTreeSet::from([first_offset]);
    runtime.block_on(store.close()).expect("close owner");
    let reopened = store::open_app_sql_store(directory.path()).expect("reopened store");
    for _ in 1..entries.len() {
        let resumed = runtime
            .block_on(reopened.sweep_agent_retention(
                directory.path(),
                policy,
                UNEXPIRED_ORPHAN_SCAN_MS,
                SINGLE_ORPHAN_SCAN_BATCH,
            ))
            .expect("resume unexpired scan");
        assert!(resumed.has_more);
        let offset = std::fs::read_to_string(&cursor)
            .expect("resumed cursor")
            .parse::<i64>()
            .expect("offset");
        assert!(offset > 0);
        assert!(offsets.insert(offset), "cursor must advance after reopening");
    }
    assert_eq!(offsets.len(), entries.len());
    let exhausted = runtime
        .block_on(reopened.sweep_agent_retention(
            directory.path(),
            policy,
            UNEXPIRED_ORPHAN_SCAN_MS,
            SINGLE_ORPHAN_SCAN_BATCH,
        ))
        .expect("finish unexpired scan");
    assert!(!exhausted.has_more);
    assert_eq!(std::fs::read_to_string(&cursor).expect("reset cursor"), "0");
    assert!(entries.iter().all(|entry| entry.is_file()));
    let mut sweeps = 0;
    while orphan.exists() && sweeps < entries.len() {
        runtime
            .block_on(reopened.sweep_agent_retention(
                directory.path(),
                policy,
                RECOVERY_FUTURE_MS,
                SINGLE_ORPHAN_SCAN_BATCH,
            ))
            .expect("resume bounded sweep");
        sweeps += 1;
    }
    assert!(sweeps > 0);
    assert!(!orphan.exists());
    let remaining = std::fs::read_dir(&root)
        .expect("retained noise")
        .collect::<std::io::Result<Vec<_>>>()
        .expect("retained entries");
    assert_eq!(remaining.len(), ORPHAN_SCAN_NOISE_ENTRIES);
    for index in 0..ORPHAN_SCAN_NOISE_ENTRIES {
        assert_eq!(std::fs::read(root.join(format!("ignored-{index}"))).expect("noise"), b"noise");
    }
}

#[test]
fn retention_reconciles_bus_and_settled_vm_references_within_terminal_bound() {
    let directory = scratch();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let fixtures =
        [record(41, REPOSITORY, 10), record(42, REPOSITORY, 20), record(43, REPOSITORY, 30)];
    assert_eq!(fixtures.len(), 3);
    for fixture in &fixtures {
        runtime.block_on(store.insert_agent_run(fixture.clone())).expect("run");
        let (next, step) = advance(fixture, RunState::Failed, RunStepKind::Execution, 2);
        runtime
            .block_on(store.transition_agent_run(fixture.run.run_id, 0, next, step))
            .expect("terminal run");
    }
    let seed = BusFixture::open(directory.path()).expect("bus fixture");
    let bus_run = fixtures[0].run.run_id.to_hex();
    seed.put_principal(&StoredBusPrincipal::agent_run(&bus_run, None, 10)).expect("bus principal");
    let vm_session = settled_vm_session(&runtime, &store, fixtures[1].run.run_id);
    let policy = AgentRetentionPolicy { terminal_run_age_ms: HISTORY_AGE_MS, max_terminal_runs: 1 };
    let sweep = runtime
        .block_on(store.sweep_agent_retention(directory.path(), policy, 40, HISTORY_BATCH_LIMIT))
        .expect("retention sweep");
    assert_eq!(sweep.removed_runs, HISTORY_BATCH_LIMIT);
    let remaining = runtime
        .block_on(store.list_agent_runs(REPOSITORY.to_owned(), None, HISTORY_PAGE_LIMIT))
        .expect("remaining runs");
    assert_eq!(remaining.rows().len(), 1);
    assert_eq!(remaining.rows()[0].run_id, fixtures[2].run.run_id);
    let detached = seed
        .principals()
        .expect("bus history")
        .into_iter()
        .find(|principal| principal.id == bus_run)
        .expect("bus principal history");
    assert!(detached.run_id.is_none());
    assert_eq!(detached.retired_at_ms, Some(40));
    assert!(
        runtime.block_on(store.get_microvm_record(vm_session)).expect("session lookup").is_none()
    );
}

#[test]
fn queued_source_worktree_survives_store_round_trip() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut queued = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    queued.source_worktree_path = Some(SOURCE_WORKTREE.to_owned());
    runtime.block_on(store.insert_agent_run(queued.clone())).expect("insert");
    let read = runtime.block_on(store.get_agent_run(queued.run.run_id)).expect("read");
    assert_eq!(read.source_worktree_path.as_deref(), Some(SOURCE_WORKTREE));
}

#[test]
fn run_origin_metadata_survives_get_and_list() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut record = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    record.run.display_name = Some(ORIGIN_DISPLAY_NAME.to_owned());
    record.run.provider = Some(ORIGIN_PROVIDER.to_owned());
    record.run.ticket_ref = Some(ORIGIN_TICKET_REF.to_owned());
    AgentRunRepository::insert(&mut connection, &record).expect("insert run");
    let read = AgentRunRepository::get(&mut connection, record.run.run_id).expect("read run");
    assert_eq!(read.run.display_name.as_deref(), Some(ORIGIN_DISPLAY_NAME));
    assert_eq!(read.run.provider.as_deref(), Some(ORIGIN_PROVIDER));
    assert_eq!(read.run.ticket_ref.as_deref(), Some(ORIGIN_TICKET_REF));
    let page = AgentRunRepository::list(&mut connection, REPOSITORY, None, MIGRATION_READ_LIMIT)
        .expect("list runs");
    assert!(page.rows().iter().any(|run| run.run_id == record.run.run_id));
    assert_eq!(page.rows().len(), 1);
    assert_eq!(page.rows()[0].display_name.as_deref(), Some(ORIGIN_DISPLAY_NAME));
    assert_eq!(page.rows()[0].provider.as_deref(), Some(ORIGIN_PROVIDER));
    assert_eq!(page.rows()[0].ticket_ref.as_deref(), Some(ORIGIN_TICKET_REF));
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

fn denial_transition_at(
    current: &AgentRunRecord,
    sequence: u64,
    seen_at_ms: i64,
) -> (AgentRunRecord, AgentRunStep) {
    let (mut next, mut step) =
        advance(current, RunState::Running, RunStepKind::EgressDenied, sequence);
    next.run.updated_at_ms = seen_at_ms;
    step.started_at_ms = seen_at_ms;
    step.finished_at_ms = Some(seen_at_ms);
    (next, step)
}

#[test]
fn unread_output_marker_survives_reopen_and_transition_until_consumed() {
    const OUTPUT_CAPACITY: usize = 1;
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(1, REPOSITORY, 10);
    AgentRunRepository::insert(&mut connection, &initial).expect("run inserted");
    AgentRunRepository::reserve_pending_output(
        &mut connection,
        initial.run.run_id,
        OUTPUT_CAPACITY,
    )
    .expect("output reserved");
    let (mut next, step) = advance(&initial, RunState::Preparing, RunStepKind::Admission, 2);
    next.run.attempt = RunAttempt::new(1);
    let mut step = step;
    step.attempt = next.run.attempt;
    AgentRunRepository::transition(
        &mut connection,
        initial.run.run_id,
        initial.run.revision,
        &next,
        &step,
    )
    .expect("run transitioned");
    drop(connection);

    let mut reopened = open_in(directory.path());
    assert!(
        !AgentRunRepository::has_unread_output(&mut reopened, initial.run.run_id)
            .expect("pending output")
    );
    assert_eq!(AgentRunRepository::unread_output_count(&mut reopened).expect("unread count"), 0);
    AgentRunRepository::promote_pending_output(&mut reopened, initial.run.run_id)
        .expect("output became unread");
    assert!(
        AgentRunRepository::has_unread_output(&mut reopened, initial.run.run_id)
            .expect("unread marker")
    );
    assert_eq!(
        AgentRunRepository::unread_output_count(&mut reopened).expect("marker count"),
        OUTPUT_CAPACITY
    );
    assert!(matches!(
        AgentRunRepository::reserve_pending_output(
            &mut reopened,
            initial.run.run_id,
            OUTPUT_CAPACITY
        ),
        Err(Error::AgentRun { reason: AgentRunError::OutputUnread { .. } })
    ));
    AgentRunRepository::consume_unread_output(&mut reopened, initial.run.run_id)
        .expect("output consumed");
    assert!(
        !AgentRunRepository::has_unread_output(&mut reopened, initial.run.run_id)
            .expect("cleared marker")
    );
    assert_eq!(AgentRunRepository::unread_output_count(&mut reopened).expect("empty markers"), 0);
}

#[test]
fn concurrent_dispatches_reserve_one_durable_output_slot() {
    const OUTPUT_CAPACITY: usize = 1;
    const CONTENDERS: usize = 2;
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let records = [record(11, REPOSITORY, 110), record(12, OTHER_REPOSITORY, 120)];
    for record in &records {
        AgentRunRepository::insert(&mut connection, record).expect("queued run");
    }
    let barrier = Arc::new(Barrier::new(CONTENDERS));
    let writers = records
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
                    CONTENDERS,
                    OUTPUT_CAPACITY,
                )
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(writers.len(), CONTENDERS);
    let results = writers
        .into_iter()
        .map(|writer| writer.join().expect("writer completed"))
        .collect::<Vec<_>>();
    assert_eq!(results.len(), CONTENDERS);
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), OUTPUT_CAPACITY);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(Error::AgentRun { reason: AgentRunError::OutputRetentionCapacity })
            ))
            .count(),
        CONTENDERS - OUTPUT_CAPACITY
    );
    let population =
        AgentRunRepository::list_reconcile(&mut connection, None, PAGE_SIZE).expect("population");
    assert_eq!(population.rows.len(), CONTENDERS);
    assert_eq!(AgentRunRepository::unread_output_count(&mut connection).expect("unread count"), 0);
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
fn agent_run_validation_reason_survives_reopen_in_run_and_step() {
    const REASON: &str = "worker profile contains an invalid environment name";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(32, REPOSITORY, 30);
    AgentRunRepository::insert(&mut connection, &initial).expect("queued run");
    let (mut failed, mut step) = advance(&initial, RunState::Failed, RunStepKind::Reconcile, 2);
    let failure = RunFailure::Validation { reason: REASON.to_owned() };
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
    .expect("persist validation reason");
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
fn cli_exit_failure_and_step_round_trip_through_run_store() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(3, REPOSITORY, 30);
    AgentRunRepository::insert(&mut connection, &initial).expect("insert run");
    let (mut failed, mut step) =
        advance(&initial, RunState::Failed, RunStepKind::Reconcile, FIRST_TRANSITION_SEQUENCE);
    let failure = RunFailure::AgentCliExited {
        code: 1,
        diagnostic: Some(
            CliExitDiagnostic::try_from("workspace routing discovery failed".to_owned())
                .expect("bounded diagnostic"),
        ),
        stderr_tail: Some(
            shared_types::agent_runtime::CliStderrTail::try_from(
                "connection failed\nrequest terminated".to_owned(),
            )
            .expect("stderr tail"),
        ),
        relay_reason: Some(RelayEndReason::Eof),
    };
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
    .expect("persist CLI failure");
    let restored =
        AgentRunRepository::get(&mut connection, initial.run.run_id).expect("restore CLI failure");
    assert_eq!(restored.run.failure, Some(failure.clone()));
    let steps = AgentRunRepository::steps_since(
        &mut connection,
        initial.run.run_id,
        Some(0),
        AGENT_RUN_PAGE_LIMIT,
    )
    .expect("restore failure step");
    assert!(!steps.is_empty());
    assert_eq!(steps.last().expect("failure step").failure.as_ref(), Some(&failure));
}

#[test]
fn agent_run_pages_and_reconcile_reads_have_population() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    for (seed, timestamp) in [(4, 40), (5, 50), (6, 60)] {
        AgentRunRepository::insert(&mut connection, &record(seed, REPOSITORY, timestamp))
            .expect("page row inserted");
    }
    AgentRunRepository::insert(&mut connection, &record(7, OTHER_REPOSITORY, 70))
        .expect("other repository inserted");
    let population = PAGE_POPULATION;
    assert!(population >= PAGE_FIXTURE_FLOOR);

    let first =
        AgentRunRepository::list(&mut connection, REPOSITORY, None, PAGE_SIZE).expect("first page");
    assert_eq!(first.rows().len(), PAGE_SIZE as usize);
    let cursor = first.next_cursor().expect("next cursor");
    let second = AgentRunRepository::list(&mut connection, REPOSITORY, Some(cursor), PAGE_SIZE)
        .expect("second page");
    assert_eq!(second.rows().len(), 1);
    assert!(second.next_cursor().is_none());
    let ids =
        first.rows().iter().chain(second.rows().iter()).map(|run| run.run_id).collect::<Vec<_>>();
    assert_eq!(ids.len() as i64, population);
    assert_eq!(ids, [6, 5, 4].map(|seed| AgentRunId::from_bytes([seed; 16])));

    let current = AgentRunRepository::get(&mut connection, AgentRunId::from_bytes([5; 16]))
        .expect("run for recovery block");
    let (blocked, step) = advance(&current, RunState::RecoveryBlocked, RunStepKind::Reconcile, 2);
    AgentRunRepository::transition(&mut connection, current.run.run_id, 0, &blocked, &step)
        .expect("recovery blocked");
    let (direct_cancel, direct_step) = advance(&blocked, RunState::Cancelled, RunStepKind::Stop, 3);
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            current.run.run_id,
            blocked.run.revision,
            &direct_cancel,
            &direct_step,
        ),
        Err(Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } })
    ));
    let (same_attempt, resume_step) =
        advance(&blocked, RunState::Queued, RunStepKind::Reconcile, 3);
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            current.run.run_id,
            blocked.run.revision,
            &same_attempt,
            &resume_step,
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::StoredRunRecord }
        })
    ));
    let paused_id = AgentRunId::from_bytes([4; 16]);
    let mut pausing = AgentRunRepository::get(&mut connection, paused_id).expect("pause candidate");
    for (sequence, state, kind) in [
        (2, RunState::Preparing, RunStepKind::Admission),
        (3, RunState::Running, RunStepKind::RunnerStart),
        (4, RunState::Pausing, RunStepKind::Pause),
        (5, RunState::Paused, RunStepKind::Pause),
    ] {
        let (next, step) = advance(&pausing, state, kind, sequence);
        AgentRunRepository::transition(
            &mut connection,
            paused_id,
            pausing.run.revision,
            &next,
            &step,
        )
        .expect("pause transition");
        pausing = next;
    }
    let terminal_id = AgentRunId::from_bytes([6; 16]);
    let mut cancelling =
        AgentRunRepository::get(&mut connection, terminal_id).expect("cancel candidate");
    for (sequence, state) in [(2, RunState::Cancelling), (3, RunState::Cancelled)] {
        let (next, step) = advance(&cancelling, state, RunStepKind::Stop, sequence);
        AgentRunRepository::transition(
            &mut connection,
            terminal_id,
            cancelling.run.revision,
            &next,
            &step,
        )
        .expect("cancel transition");
        cancelling = next;
    }
    let reconcile = AgentRunRepository::list_reconcile(&mut connection, None, PAGE_SIZE)
        .expect("reconcile page");
    let reconcile_population = RECONCILE_POPULATION;
    assert!(reconcile_population >= PAGE_FIXTURE_FLOOR);
    assert_eq!(reconcile.rows.len(), PAGE_SIZE as usize);
    let cursor = reconcile.next_cursor.as_deref().expect("reconcile cursor");
    let remainder = AgentRunRepository::list_reconcile(&mut connection, Some(cursor), PAGE_SIZE)
        .expect("reconcile remainder");
    assert_eq!(reconcile.rows.len() + remainder.rows.len(), reconcile_population as usize);
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .all(|record| record.task_ref.starts_with("task-"))
    );
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .any(|record| record.run.state == RunState::RecoveryBlocked)
    );
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .any(|record| record.run.state == RunState::Paused)
    );
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .all(|record| record.run.state != RunState::Cancelled)
    );

    let events = AgentRunRepository::events_since(&mut connection, REPOSITORY, 0, PAGE_SIZE)
        .expect("events");
    assert_eq!(events.len(), PAGE_SIZE as usize);
    assert_eq!(events[0].run_id, AgentRunId::from_bytes([4; 16]));
    assert_eq!(events[1].run_id, current.run.run_id);
    assert!(events[0].sequence > 0);
    assert!(events[0].sequence < events[1].sequence);
    let replay = AgentRunRepository::events_since(
        &mut connection,
        REPOSITORY,
        events[1].sequence,
        PAGE_SIZE,
    )
    .expect("event replay");
    assert_eq!(replay.len(), PAGE_SIZE as usize);
    assert!(replay[0].sequence > events[1].sequence);

    let (mut resumed, mut resume_step) =
        advance(&blocked, RunState::Queued, RunStepKind::Reconcile, 3);
    resumed.run.attempt = RunAttempt::new(blocked.run.attempt.value() + 1);
    resume_step.attempt = resumed.run.attempt;
    AgentRunRepository::transition(
        &mut connection,
        blocked.run.run_id,
        blocked.run.revision,
        &resumed,
        &resume_step,
    )
    .expect("reviewed run requeued with new attempt");
}

#[test]
fn agent_run_rejects_invalid_metadata_and_repository_queries() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut invalid = record(8, REPOSITORY, 80);
    invalid.owner_instance_id = Some("x".repeat(OVERSIZE_METADATA_BYTES));
    assert!(matches!(
        AgentRunRepository::insert(&mut connection, &invalid),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::StoredRunRecord }
        })
    ));
    invalid.owner_instance_id = None;
    invalid.run.repository_id = "\n".to_owned();
    assert!(matches!(
        AgentRunRepository::insert(&mut connection, &invalid),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentRunDtoValidation
            }
        })
    ));
    assert!(matches!(
        AgentRunRepository::list(&mut connection, "\n", None, 1),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentRunDtoValidation
            }
        })
    ));
    assert!(matches!(
        AgentRunRepository::events_since(&mut connection, "\n", 0, 1),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest {
                site: InvalidRequestSite::AgentRunDtoValidation
            }
        })
    ));
    assert!(matches!(
        AgentRunRepository::list(
            &mut connection,
            REPOSITORY,
            Some("x".repeat(OVERSIZE_CURSOR_BYTES).as_str()),
            1,
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::StoredRunRecord }
        })
    ));
    assert!(matches!(
        AgentRunRepository::list(
            &mut connection,
            REPOSITORY,
            Some(format!("+1:{}", AgentRunId::from_bytes([8; 16])).as_str()),
            1,
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::StoredRunRecord }
        })
    ));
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

fn settled_vm_session(
    runtime: &tokio::runtime::Runtime,
    store: &SqlStore,
    run_id: AgentRunId,
) -> shared_types::microvm::MicroVmSessionId {
    use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
    let session = SessionDescription::new(
        run_id,
        IsolationClass::MicroVm,
        GuestArchitecture::Aarch64,
        "a".repeat(64),
    )
    .expect("session description");
    let id = session.session_id.clone();
    let record = NewMicroVmRecord {
        session,
        run_fence: 0,
        sidecar_digest: None,
        process_identity: "process".to_owned(),
        scratch_path: "/scratch".to_owned(),
        worktree_identity: "worktree".to_owned(),
        user_layer: None,
    };
    runtime.block_on(store.record_microvm_preparing(record)).expect("settled session");
    for (expected, next) in [
        (MicroVmState::Preparing, MicroVmState::Booting),
        (MicroVmState::Booting, MicroVmState::Ready),
        (MicroVmState::Ready, MicroVmState::Stopping),
        (MicroVmState::Stopping, MicroVmState::Stopped),
    ] {
        runtime
            .block_on(store.transition_microvm_state(id.clone(), expected, next))
            .expect("settle session");
    }
    id
}
