use std::collections::BTreeSet;
use std::sync::{Arc, Barrier};

use diesel::connection::SimpleConnection;
use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel_migrations::MigrationHarness;
use shared_errors::AgentHistoryRejection;
use shared_errors::{AgentRunError, AgentRunOutputInvalidCause, Error, InvalidRequestSite};
use shared_types::agent_history::{AgentHistoryWorktreeAvailability, AgentRetentionPolicy};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, CliExitDiagnostic, IsolationClass, RelayEndReason,
    RunAttempt, RunFailure, RunGroupId, RunKind, RunState, RunStepKind, RunStepState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::microvm::{EGRESS_HTTPS_PORT, EgressDenyReason};
use shared_types::repository_insights::AgentRunUsage;
use store::{
    AGENT_ARTIFACTS_PER_RUN_MAX, AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX, AGENT_RUN_PAGE_LIMIT,
    AgentArtifactWriteInput, AgentEgressDenialRecordInput, AgentRunRecord, AgentRunRepository,
    MIGRATIONS, open_migrated, sql_database_path,
};

use crate::sql_support::{
    applied_migration_versions, open_in, revert_after, scratch, user_table_names,
};

const USAGE_NULLABLE_VERSION: &str = "00000000000106";
const USAGE_VERSION: &str = "00000000000105";
const USAGE_PREVIOUS_VERSION: &str = "00000000000104";
const USAGE_TABLE: &str = "agent_run_usage";
const SESSION_INBOX_PREVIOUS_VERSION: &str = "00000000000087";
const SESSION_INBOX_VERSION: &str = "00000000000088";
const PROCESS_IDENTITY_PREVIOUS_VERSION: &str = "00000000000089";
const PROCESS_IDENTITY_VERSION: &str = "00000000000091";
const RESERVED_MIGRATION_VERSION: &str = "00000000000090";
const WAITING_PREVIOUS_VERSION: &str = "00000000000082";
const WAITING_VERSION: &str = "00000000000083";
const SETTLEMENT_PREVIOUS_VERSION: &str = "00000000000076";
const SETTLEMENT_VERSION: &str = "00000000000077";
const INPUT_VERSION: &str = "00000000000073";
const PRE_INPUT_VERSION: &str = "00000000000072";
const UNREAD_OUTPUT_VERSION: &str = "00000000000074";
const SOURCE_WORKTREE_VERSION: &str = "00000000000075";
const MODEL_POOL_PREVIOUS_VERSION: &str = SETTLEMENT_VERSION;
const MODEL_POOL_VERSION: &str = "00000000000078";
const SOURCE_WORKTREE: &str = "/tmp/gitvane-agent-source";
const AGENT_RUNS_VERSION: &str = "00000000000061";
const PREVIOUS_VERSION: &str = "00000000000060";
const MIGRATION_COUNT: usize = crate::sql_support::EMBEDDED_MIGRATION_COUNT;
const EXPECTED_RUNS: usize = 2;
const EXPECTED_STEPS: usize = 5;
const SEEDED_RUN_ROWS: usize = 1;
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

#[test]
fn locked_agent_run_reads_report_typed_store_busy() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    drop(open_migrated(&path).expect("migrated database"));
    let mut writer = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    writer
        .batch_execute("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE")
        .expect("exclusive writer");
    let mut reader = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("reader connection");
    reader.batch_execute("PRAGMA busy_timeout = 0").expect("reader timeout");
    let error = AgentRunRepository::list_reconcile(&mut reader, None, AGENT_RUN_PAGE_LIMIT)
        .expect_err("exclusive writer must block reconciliation");
    assert!(matches!(error, Error::StoreBusy { .. }));
    let terminal =
        AgentRunRepository::list_terminal_direct_process_identities(&mut reader, None, 1)
            .expect_err("exclusive writer must block process identity recovery");
    assert!(matches!(terminal, Error::StoreBusy { .. }));
    let process_identity = AgentRunRepository::get_process_identity(
        &mut reader,
        AgentRunId::from_bytes([1; 16]),
        RunAttempt::new(1),
        1,
    )
    .expect_err("exclusive writer must block process identity reads");
    assert!(matches!(process_identity, Error::StoreBusy { .. }));
    let listed = AgentRunRepository::list(&mut reader, REPOSITORY, None, AGENT_RUN_PAGE_LIMIT)
        .expect_err("exclusive writer must block run listing");
    assert!(matches!(listed, Error::StoreBusy { .. }));
    let found = AgentRunRepository::get(&mut reader, AgentRunId::from_bytes([1; 16]))
        .expect_err("exclusive writer must block run lookup");
    assert!(matches!(found, Error::StoreBusy { .. }));
    writer.batch_execute("COMMIT").expect("writer release");
}

#[test]
fn immediate_writer_reports_busy_for_agent_run_output_reservation() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    drop(open_migrated(&path).expect("migrated database"));
    let mut writer = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    let mut contender = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("contender connection");
    contender.batch_execute("PRAGMA busy_timeout = 0").expect("contender timeout");
    writer
        .immediate_transaction::<(), diesel::result::Error, _>(|_| {
            let error = AgentRunRepository::reserve_pending_output(
                &mut contender,
                AgentRunId::from_bytes([1; 16]),
                1,
            )
            .expect_err("second writer must be busy");
            assert!(matches!(error, Error::StoreBusy { .. }));
            Ok(())
        })
        .expect("writer release");
}

#[test]
fn agent_run_usage_migration_is_additive_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, USAGE_PREVIOUS_VERSION);
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    assert!(!before.iter().any(|table| table == USAGE_TABLE));
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply usage migration");
    assert_eq!(applied.to_string(), USAGE_VERSION);
    let after = user_table_names(&mut connection);
    assert!(after.len() > before.len());
    assert!(after.iter().any(|table| table == USAGE_TABLE));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert usage migration");
    assert_eq!(reverted.to_string(), USAGE_VERSION);
    assert_eq!(user_table_names(&mut connection), before);
}

#[test]
fn agent_run_usage_nullable_migration_preserves_rows_and_rolls_back_partial_usage() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, USAGE_VERSION);
    let first = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &first).expect("existing run");
    diesel::sql_query("INSERT INTO agent_run_usage (run_id, input_tokens, output_tokens, cached_input_tokens, cache_creation_input_tokens, cost_micros_usd) VALUES (?, 12, 4, 3, 2, 77)")
        .bind::<Text, _>(first.run.run_id.to_hex())
        .execute(&mut connection)
        .expect("existing usage");
    let applied = connection.run_next_migration(MIGRATIONS).expect("nullable usage migration");
    assert_eq!(applied.to_string(), USAGE_NULLABLE_VERSION);
    let retained: i64 =
        diesel::sql_query("SELECT input_tokens AS count FROM agent_run_usage WHERE run_id = ?")
            .bind::<Text, _>(first.run.run_id.to_hex())
            .get_result::<RowCount>(&mut connection)
            .expect("retained usage")
            .count;
    assert_eq!(retained, 12);
    let second = record(SECOND_MIGRATION_RUN_SEED, REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &second).expect("new run");
    diesel::sql_query("INSERT INTO agent_run_usage (run_id, input_tokens) VALUES (?, 5)")
        .bind::<Text, _>(second.run.run_id.to_hex())
        .execute(&mut connection)
        .expect("partial usage");
    let missing: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_run_usage WHERE run_id = ? AND output_tokens IS NULL AND cached_input_tokens IS NULL AND cache_creation_input_tokens IS NULL")
        .bind::<Text, _>(second.run.run_id.to_hex())
        .get_result::<RowCount>(&mut connection)
        .expect("unreported token fields")
        .count;
    assert_eq!(missing, 1);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("rollback nullable usage");
    assert_eq!(reverted.to_string(), USAGE_NULLABLE_VERSION);
    let rolled_back =
        diesel::sql_query("SELECT input_tokens AS count FROM agent_run_usage WHERE run_id = ?")
            .bind::<Text, _>(second.run.run_id.to_hex())
            .get_result::<RowCount>(&mut connection)
            .expect("rolled back partial usage")
            .count;
    assert_eq!(rolled_back, 5);
    let zeroed: i64 = diesel::sql_query("SELECT output_tokens + cached_input_tokens + cache_creation_input_tokens AS count FROM agent_run_usage WHERE run_id = ?")
        .bind::<Text, _>(second.run.run_id.to_hex())
        .get_result::<RowCount>(&mut connection)
        .expect("rolled back omitted usage")
        .count;
    assert_eq!(zeroed, 0);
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
const PRE_SOURCE_WORKTREE_RUN_INSERT: &str = "INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
const INPUT_SCHEMA_RUN_SELECT: &str =
    "SELECT run_id, task_ref, input_json FROM agent_runs WHERE run_id = ?";
const UNREAD_OUTPUT_TABLE: &str = "agent_run_unread_output";
const UNREAD_OUTPUT_TABLE_COUNT: usize = 1;
const MODEL_POOL_TABLE_COUNT: usize = 1;
const PAGE_FIXTURE_FLOOR: i64 = 2;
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
const ARTIFACT_MIGRATION_PREVIOUS_VERSION: &str = "00000000000080";
const ARTIFACT_MIGRATION_VERSION: &str = "00000000000081";
const ARTIFACT_TABLE: &str = "agent_artifacts";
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
const ORIGIN_PREVIOUS_VERSION: &str = "00000000000100";
const ORIGIN_VERSION: &str = "00000000000101";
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
        drop(connection);
        let path = sql_database_path(directory.path());
        let barrier = Arc::new(Barrier::new(ADMISSION_CONTENDERS));
        let writers = [first, second]
            .into_iter()
            .map(|record| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let mut connection = open_migrated(&path).expect("writer opened");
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
        let mut connection = open_migrated(&path).expect("reopened store");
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
        connection: &mut SqliteConnection,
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
fn process_identity_migration_91_is_additive_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let versions = applied_migration_versions(&mut connection);
    assert_eq!(versions.len(), MIGRATION_COUNT);
    assert!(!versions.iter().any(|version| version == RESERVED_MIGRATION_VERSION));
    revert_after(&mut connection, PROCESS_IDENTITY_PREVIOUS_VERSION);
    let before_tables = user_table_names(&mut connection);
    assert!(!before_tables.is_empty());
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &run).expect("insert prior run");
    let applied = connection.run_next_migration(MIGRATIONS).expect("process identity migration");
    assert_eq!(applied.to_string(), PROCESS_IDENTITY_VERSION);
    assert_eq!(user_table_names(&mut connection).len(), before_tables.len() + 1);
    assert_input_schema_run(&mut connection, &run);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert process identity");
    assert_eq!(reverted.to_string(), PROCESS_IDENTITY_VERSION);
    assert_eq!(user_table_names(&mut connection), before_tables);
    assert_input_schema_run(&mut connection, &run);
    connection.run_pending_migrations(MIGRATIONS).expect("restore current schema");
    assert_eq!(AgentRunRepository::get(&mut connection, run.run.run_id).expect("run remains"), run);
}

#[test]
fn waiting_migration_83_is_additive_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, WAITING_PREVIOUS_VERSION);
    let before_tables = user_table_names(&mut connection);
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    seed_run_without_source_worktree(&mut connection, &run);
    let applied = connection.run_next_migration(MIGRATIONS).expect("waiting migration");
    assert_eq!(applied.to_string(), WAITING_VERSION);
    assert_eq!(user_table_names(&mut connection), before_tables);
    assert_input_schema_run(&mut connection, &run);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("waiting rollback");
    assert_eq!(reverted.to_string(), WAITING_VERSION);
    assert_eq!(user_table_names(&mut connection), before_tables);
    assert_input_schema_run(&mut connection, &run);
    connection.run_pending_migrations(MIGRATIONS).expect("restore current schema");
    assert_eq!(
        AgentRunRepository::get(&mut connection, run.run.run_id).expect("preserved run"),
        run
    );
}

#[test]
fn session_retirement_resolves_queued_deliveries_and_preserves_history() {
    let directory = scratch();
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let run_id = run.run.run_id;
    {
        let mut connection = open_in(directory.path());
        AgentRunRepository::insert(&mut connection, &run).expect("insert");
        let (preparing, step) =
            advance(&run, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
        AgentRunRepository::transition(
            &mut connection,
            run_id,
            run.run.revision,
            &preparing,
            &step,
        )
        .expect("prepare");
        let (running, step) = advance(
            &preparing,
            RunState::Running,
            RunStepKind::RunnerStart,
            SECOND_TRANSITION_SEQUENCE,
        );
        AgentRunRepository::transition(
            &mut connection,
            run_id,
            preparing.run.revision,
            &running,
            &step,
        )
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
        AgentRunRepository::transition(
            &mut connection,
            run_id,
            running.run.revision,
            &waiting,
            &step,
        )
        .expect("wait");
    }
    let mut reopened = open_in(directory.path());
    let stored = AgentRunRepository::get(&mut reopened, run_id).expect("reopen waiting run");
    assert_eq!(stored.run.state, RunState::WaitingForAccount);
    assert_eq!(stored.run.waiting_reset_at_ms, Some(WAITING_RESET_AT_MS));
    assert_eq!(
        stored.resume_session_id.as_ref().map(CliSessionId::as_str),
        Some(RESUME_SESSION_ID)
    );
    let session_principals: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id WHERE p.run_id = ? AND p.kind = 'agent_session' AND p.session_id = ? AND p.retired_at_ms IS NULL AND m.mode = 'accept'")
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(RESUME_SESSION_ID)
        .get_result::<RowCount>(&mut reopened)
        .expect("session principal population")
        .count;
    assert_eq!(session_principals, 1);
    let session = diesel::sql_query("SELECT id FROM bus_principals WHERE run_id = ? AND kind = 'agent_session' AND retired_at_ms IS NULL")
        .bind::<Text, _>(run_id.to_hex())
        .get_result::<PrincipalIdRow>(&mut reopened)
        .expect("active session inbox");
    reopened.batch_execute("INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('retirement-thread', 'note', 1)")
        .expect("retirement thread");
    for state in ["pending", "held", "leased"] {
        let id = format!("retirement-{state}");
        diesel::sql_query("INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES (?, 'retirement-thread', ?, 'agent', 'note', 'body', 'digest', ?, 0, 1)")
            .bind::<Text, _>(&id)
            .bind::<Text, _>(&session.id)
            .bind::<Text, _>(&id)
            .execute(&mut reopened)
            .expect("retirement message");
        let lease_time = (state == "leased").then_some(WAITING_RESET_AT_MS);
        let lease_owner = (state == "leased").then_some("owner");
        diesel::sql_query("INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state, lease_owner, lease_fence, claimed_at_ms, leased_until_ms) SELECT ?, id, seq, ?, ?, ?, ?, ?, ? FROM bus_messages WHERE id = ?")
            .bind::<Text, _>(format!("delivery-{state}"))
            .bind::<Text, _>(&session.id)
            .bind::<Text, _>(state)
            .bind::<Nullable<Text>, _>(lease_owner)
            .bind::<Nullable<BigInt>, _>(lease_time.map(|_| 1_i64))
            .bind::<Nullable<BigInt>, _>(lease_time)
            .bind::<Nullable<BigInt>, _>(lease_time)
            .bind::<Text, _>(&id)
            .execute(&mut reopened)
            .expect("queued session delivery");
    }
    let queued: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE recipient_id = ? AND state IN ('pending', 'held', 'leased')")
        .bind::<Text, _>(&session.id)
        .get_result::<RowCount>(&mut reopened)
        .expect("queued delivery population")
        .count;
    assert_eq!(queued, RETIRED_DELIVERY_COUNT);
    let (mut failed, step) =
        advance(&stored, RunState::Failed, RunStepKind::Reconcile, WAITING_STEP_SEQUENCE + 1);
    failed.resume_session_id = None;
    failed.run.waiting_reset_at_ms = None;
    failed.run.failure = Some(RunFailure::Persistence);
    AgentRunRepository::transition(&mut reopened, run_id, stored.run.revision, &failed, &step)
        .expect("retire session");
    let retired: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals WHERE run_id = ? AND kind = 'agent_session' AND retired_at_ms IS NOT NULL")
        .bind::<Text, _>(run_id.to_hex())
        .get_result::<RowCount>(&mut reopened)
        .expect("retired session population")
        .count;
    assert_eq!(retired, 1);
    let resolved: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_deliveries WHERE recipient_id = ? AND state = 'refused' AND refusal_reason = 'recipient_retired' AND lease_owner IS NULL AND lease_fence IS NULL AND claimed_at_ms IS NULL AND leased_until_ms IS NULL")
        .bind::<Text, _>(&session.id)
        .get_result::<RowCount>(&mut reopened)
        .expect("retained terminal receipts")
        .count;
    assert_eq!(resolved, RETIRED_DELIVERY_COUNT);
    let history: i64 = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM bus_messages WHERE id LIKE 'retirement-%'",
    )
    .get_result::<RowCount>(&mut reopened)
    .expect("message history")
    .count;
    assert_eq!(history, RETIRED_DELIVERY_COUNT);
}

#[test]
fn agent_session_inbox_migration_88_backfills_without_resetting_modes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, SESSION_INBOX_PREVIOUS_VERSION);
    let run_id = AgentRunId::from_bytes([28; 16]).to_hex();
    diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES (?, 'group', ?, 'local_task', 'task', 'idle', 'direct_process', 0, 0, 'none', 1, 2, ?)")
        .bind::<Text, _>(&run_id)
        .bind::<Text, _>(REPOSITORY)
        .bind::<Text, _>(RESUME_SESSION_ID)
        .execute(&mut connection)
        .expect("pre-migration session");
    diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, created_at_ms) VALUES (?, 'agent_run', ?, 1)")
        .bind::<Text, _>(&run_id)
        .bind::<Text, _>(&run_id)
        .execute(&mut connection)
        .expect("pre-migration run principal");
    let applied = connection.run_pending_migrations(MIGRATIONS).expect("session inbox migrations");
    assert!(applied.iter().any(|migration| migration.to_string() == SESSION_INBOX_VERSION));
    assert!(
        applied.iter().any(
            |migration| migration.to_string() == crate::sql_support::latest_migration_version()
        )
    );
    let active: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id WHERE p.run_id = ? AND p.session_id = ? AND p.kind = 'agent_session' AND p.retired_at_ms IS NULL AND m.mode = 'accept'")
        .bind::<Text, _>(&run_id)
        .bind::<Text, _>(RESUME_SESSION_ID)
        .get_result::<RowCount>(&mut connection)
        .expect("backfilled inbox population")
        .count;
    assert_eq!(active, 1);
    let run_mailbox: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id WHERE p.run_id = ? AND p.kind = 'agent_run' AND m.mode = 'accept'")
        .bind::<Text, _>(&run_id)
        .get_result::<RowCount>(&mut connection)
        .expect("backfilled run mailbox population")
        .count;
    assert_eq!(run_mailbox, 1);
    diesel::sql_query("UPDATE bus_mailboxes SET mode = 'refuse' WHERE principal_id IN (SELECT id FROM bus_principals WHERE run_id = ? AND kind = 'agent_session')")
        .bind::<Text, _>(&run_id)
        .execute(&mut connection)
        .expect("change persisted mode");
    revert_after(&mut connection, SESSION_INBOX_PREVIOUS_VERSION);
    let reapplied =
        connection.run_pending_migrations(MIGRATIONS).expect("reapply session migration");
    assert!(reapplied.iter().any(|migration| migration.to_string() == SESSION_INBOX_VERSION));
    assert!(
        reapplied.iter().any(
            |migration| migration.to_string() == crate::sql_support::latest_migration_version()
        )
    );
    let persisted: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM bus_principals p JOIN bus_mailboxes m ON m.principal_id = p.id WHERE p.run_id = ? AND p.kind = 'agent_session' AND p.retired_at_ms IS NULL AND m.mode = 'refuse'")
        .bind::<Text, _>(&run_id)
        .get_result::<RowCount>(&mut connection)
        .expect("persisted inbox population")
        .count;
    assert_eq!(persisted, 1);
}

#[test]
fn pending_idle_wake_includes_only_the_current_session_inbox() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    connection.batch_execute("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms, resume_session_id) VALUES ('0123456789abcdef0123456789abcdef', 'group', 'repo', 'local_task', 'task', 'idle', 'direct_process', 0, 0, 'none', 1, 1, 'session-one'); INSERT INTO bus_principals (id, kind, run_id, session_id, created_at_ms) VALUES ('0123456789abcdef0123456789abcdef', 'agent_run', '0123456789abcdef0123456789abcdef', NULL, 1), ('current-session', 'agent_session', '0123456789abcdef0123456789abcdef', 'session-one', 1); INSERT INTO bus_threads (id, kind, created_at_ms) VALUES ('wake-thread', 'note', 1); INSERT INTO bus_messages (id, thread_id, sender_id, provenance, kind, body, body_digest, idempotency_key, hop_count, sent_at_ms) VALUES ('wake-message', 'wake-thread', '0123456789abcdef0123456789abcdef', 'agent', 'note', 'wake', 'digest', 'wake-key', 0, 1); INSERT INTO bus_deliveries (id, message_id, message_seq, recipient_id, state) SELECT 'session-wake-delivery', id, seq, 'current-session', 'pending' FROM bus_messages WHERE id = 'wake-message';")
        .expect("session delivery population");
    drop(connection);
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
    runtime.block_on(store.close()).expect("close store");
    let mut connection = open_in(directory.path());
    connection.batch_execute("UPDATE agent_runs SET resume_session_id = 'session-two' WHERE run_id = '0123456789abcdef0123456789abcdef'").expect("replace session");
    drop(connection);
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("reopen store"));
    let stale =
        runtime.block_on(store.pending_agent_run_inbox_wake(run_id, 0)).expect("stale wake");
    assert!(stale.is_none());
    let bus = store.bus().expect("reopened GUI bus capability");
    let stale_signal = runtime
        .block_on(bus.pending_bus_delivery_sequences(SESSION_WAKE_RUN_ID.to_owned()))
        .expect("stale signal");
    assert!(stale_signal.is_empty());
}

#[derive(QueryableByName)]
struct DetachedPrincipal {
    #[diesel(sql_type = Nullable<Text>)]
    run_id: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    retired_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct RowCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct PrincipalIdRow {
    #[diesel(sql_type = Text)]
    id: String,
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
fn artifacts_migration_81_is_additive_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, ARTIFACT_MIGRATION_PREVIOUS_VERSION);
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    assert!(!before.iter().any(|table| table == ARTIFACT_TABLE));
    let run = record(36, REPOSITORY, 10);
    seed_run_without_source_worktree(&mut connection, &run);
    let applied = connection.run_next_migration(MIGRATIONS).expect("artifact migration");
    assert_eq!(applied.to_string(), ARTIFACT_MIGRATION_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() + 1);
    assert!(after.iter().any(|table| table == ARTIFACT_TABLE));
    assert_input_schema_run(&mut connection, &run);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("artifact rollback");
    assert_eq!(reverted.to_string(), ARTIFACT_MIGRATION_VERSION);
    assert_eq!(user_table_names(&mut connection), before);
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
    let mut connection = open_in(directory.path());
    let bus_run = fixtures[0].run.run_id.to_hex();
    diesel::sql_query("INSERT INTO bus_principals (id, kind, run_id, owner_fence, created_at_ms) VALUES (?, 'agent_run', ?, 0, 10)")
        .bind::<Text, _>(&bus_run).bind::<Text, _>(&bus_run)
        .execute(&mut connection).expect("bus principal");
    let vm_run = fixtures[1].run.run_id.to_hex();
    diesel::sql_query("INSERT INTO microvm_sessions (session_id, run_id, run_fence, architecture, isolation_class, state, guest_digest, process_identity, scratch_path, worktree_identity, created_at_ms, updated_at_ms) VALUES ('retention-session', ?, 0, 'aarch64', 'microVm', 'stopped', ?, 'process', '/tmp/scratch', 'worktree', 20, 21)")
        .bind::<Text, _>(&vm_run).bind::<Text, _>("a".repeat(64))
        .execute(&mut connection).expect("settled session");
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
    let detached =
        diesel::sql_query("SELECT run_id, retired_at_ms FROM bus_principals WHERE id = ?")
            .bind::<Text, _>(&bus_run)
            .get_result::<DetachedPrincipal>(&mut connection)
            .expect("bus history");
    assert!(detached.run_id.is_none());
    assert_eq!(detached.retired_at_ms, Some(40));
    let sessions: i64 =
        diesel::sql_query("SELECT COUNT(*) AS count FROM microvm_sessions WHERE run_id = ?")
            .bind::<Text, _>(&vm_run)
            .get_result::<RowCount>(&mut connection)
            .expect("sessions")
            .count;
    assert_eq!(sessions, 0);
}

fn settled_missing_source(mut record: AgentRunRecord) -> AgentRunRecord {
    record.run.state = RunState::Failed;
    record.run.failure = Some(RunFailure::Admission);
    record.run.revision += 1;
    record.ended_at_ms = Some(record.run.updated_at_ms);
    record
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

#[test]
fn run_origin_migration_keeps_existing_runs_unattributed() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    AgentRunRepository::insert(&mut connection, &record).expect("insert historical run");
    revert_after(&mut connection, ORIGIN_PREVIOUS_VERSION);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply origin migration");
    assert_eq!(applied.to_string(), ORIGIN_VERSION);
    let read =
        AgentRunRepository::get(&mut connection, record.run.run_id).expect("read migrated run");
    assert_eq!(read.run.display_name, None);
    assert_eq!(read.run.provider, None);
    assert_eq!(read.run.ticket_ref, None);
}

#[test]
fn migration_77_fails_only_queued_runs_missing_the_source_worktree() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, SETTLEMENT_PREVIOUS_VERSION);
    let missing = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let mut recorded =
        record(SECOND_MIGRATION_RUN_SEED, REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    recorded.source_worktree_path = Some(SOURCE_WORKTREE.to_owned());
    let fixtures = [&missing, &recorded];
    assert_eq!(fixtures.len(), EXPECTED_RUNS);
    for fixture in fixtures {
        seed_run_without_source_worktree(&mut connection, fixture);
    }
    diesel::sql_query("UPDATE agent_runs SET source_worktree_path = ? WHERE run_id = ?")
        .bind::<Text, _>(SOURCE_WORKTREE)
        .bind::<Text, _>(recorded.run.run_id.to_hex())
        .execute(&mut connection)
        .expect("record source worktree");
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply migration 77");
    assert_eq!(applied.to_string(), SETTLEMENT_VERSION);
    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    assert_eq!(
        AgentRunRepository::get(&mut connection, missing.run.run_id).expect("settled run"),
        settled_missing_source(missing)
    );
    assert_eq!(
        AgentRunRepository::get(&mut connection, recorded.run.run_id).expect("recorded run"),
        recorded
    );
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

fn encoded<T: serde::Serialize>(value: T) -> String {
    let value = serde_json::to_value(value).expect("serialize run field");
    value.as_str().expect("string run field").to_owned()
}

pub(crate) fn seed_run_without_source_worktree(
    connection: &mut diesel::SqliteConnection,
    record: &AgentRunRecord,
) {
    use diesel::sql_types::{BigInt, Text};

    let inserted = diesel::sql_query(PRE_SOURCE_WORKTREE_RUN_INSERT)
        .bind::<Text, _>(record.run.run_id.to_hex())
        .bind::<Text, _>(record.run.run_group_id.as_str())
        .bind::<Text, _>(&record.run.repository_id)
        .bind::<Text, _>(encoded(record.run.kind))
        .bind::<Text, _>(&record.task_ref)
        .bind::<Text, _>(encoded(record.run.state))
        .bind::<Text, _>(encoded(record.run.required_isolation))
        .bind::<BigInt, _>(i64::try_from(record.run.attempt.value()).expect("attempt fits"))
        .bind::<BigInt, _>(i64::try_from(record.run.revision).expect("revision fits"))
        .bind::<Text, _>(encoded(record.run.disposition))
        .bind::<BigInt, _>(record.run.created_at_ms)
        .bind::<BigInt, _>(record.run.updated_at_ms)
        .execute(connection)
        .expect("pre-input run inserted");
    assert_eq!(inserted, SEEDED_RUN_ROWS);
}

#[derive(QueryableByName)]
struct InputSchemaRunRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    run_id: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    task_ref: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    input_json: Option<String>,
}

fn assert_input_schema_run(connection: &mut diesel::SqliteConnection, record: &AgentRunRecord) {
    let row: InputSchemaRunRow = diesel::sql_query(INPUT_SCHEMA_RUN_SELECT)
        .bind::<diesel::sql_types::Text, _>(record.run.run_id.to_hex())
        .get_result(connection)
        .expect("input schema run");
    assert_eq!(row.run_id, record.run.run_id.to_hex());
    assert_eq!(row.task_ref, record.task_ref);
    assert_eq!(row.input_json, None);
}

#[test]
fn model_account_pool_migration_preserves_existing_agent_runs() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MODEL_POOL_PREVIOUS_VERSION);
    let before = user_table_names(&mut connection);
    assert!(before.len() > MODEL_POOL_TABLE_COUNT);
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    seed_run_without_source_worktree(&mut connection, &run);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply model pool migration");
    assert_eq!(applied.to_string(), MODEL_POOL_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() + MODEL_POOL_TABLE_COUNT);
    assert!(after.iter().any(|table| table == "model_account_pool_state"));
    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    assert_eq!(
        AgentRunRepository::get(&mut connection, run.run.run_id).expect("run survives"),
        run
    );
}

#[test]
fn agent_run_migration_up_down_preserves_rows() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        embedded.iter().map(|entry| entry.name().version().to_string()).collect();
    let expected_versions: Vec<String> = crate::sql_support::expected_migration_versions();
    assert_eq!(versions, expected_versions);
    assert_eq!(
        versions.last().map(String::as_str),
        Some(crate::sql_support::latest_migration_version().as_str())
    );

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, AGENT_RUNS_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert agent runs");
    assert_eq!(reverted.to_string(), AGENT_RUNS_VERSION);
    let before_versions = applied_migration_versions(&mut connection);
    assert_eq!(before_versions.len(), crate::sql_support::migration_number(PREVIOUS_VERSION));
    assert_eq!(before_versions.last().map(String::as_str), Some(PREVIOUS_VERSION));
    let before_tables = user_table_names(&mut connection);
    assert!(before_tables.len() > 1);
    diesel::sql_query(
        "INSERT INTO recent_repository (profile, path, opened_at) VALUES ('release', '/prior', 1)",
    )
    .execute(&mut connection)
    .expect("existing row inserted");

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply agent runs");
    assert_eq!(applied.to_string(), AGENT_RUNS_VERSION);
    let after_tables = user_table_names(&mut connection);
    assert_eq!(after_tables.len(), before_tables.len() + 2);
    assert!(after_tables.iter().any(|table| table == "agent_runs"));
    assert!(after_tables.iter().any(|table| table == "agent_run_steps"));

    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    let first = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let second = record(SECOND_MIGRATION_RUN_SEED, REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    let fixtures = [&first, &second];
    assert_eq!(fixtures.len(), EXPECTED_RUNS);
    for fixture in fixtures {
        AgentRunRepository::insert(&mut connection, fixture).expect("run inserted");
    }
    let (first_preparing, first_step) =
        advance(&first, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    AgentRunRepository::transition(
        &mut connection,
        first.run.run_id,
        first.run.revision,
        &first_preparing,
        &first_step,
    )
    .expect("first transition");
    let (first_running, second_step) = advance(
        &first_preparing,
        RunState::Running,
        RunStepKind::RunnerStart,
        SECOND_TRANSITION_SEQUENCE,
    );
    AgentRunRepository::transition(
        &mut connection,
        first.run.run_id,
        first_preparing.run.revision,
        &first_running,
        &second_step,
    )
    .expect("second transition");
    let (second_preparing, third_step) =
        advance(&second, RunState::Preparing, RunStepKind::Admission, FIRST_TRANSITION_SEQUENCE);
    AgentRunRepository::transition(
        &mut connection,
        second.run.run_id,
        second.run.revision,
        &second_preparing,
        &third_step,
    )
    .expect("third transition");

    let run_rows =
        AgentRunRepository::list(&mut connection, REPOSITORY, None, MIGRATION_READ_LIMIT)
            .expect("runs read");
    assert_eq!(run_rows.rows().len(), EXPECTED_RUNS);
    let first_steps = AgentRunRepository::steps_since(
        &mut connection,
        first.run.run_id,
        Some(0),
        MIGRATION_READ_LIMIT,
    )
    .expect("first steps");
    let second_steps = AgentRunRepository::steps_since(
        &mut connection,
        second.run.run_id,
        Some(0),
        MIGRATION_READ_LIMIT,
    )
    .expect("second steps");
    assert_eq!(first_steps.len() + second_steps.len(), EXPECTED_STEPS);
    assert_eq!(first_steps[0].run_state, RunState::Queued);
    assert_eq!(first_steps[1].kind, RunStepKind::Admission);
    assert_eq!(first_steps[2].kind, RunStepKind::RunnerStart);
    assert_eq!(second_steps[0].run_state, RunState::Queued);
    assert_eq!(second_steps[1].kind, RunStepKind::Admission);
    assert_eq!(
        AgentRunRepository::get(&mut connection, first.run.run_id).expect("run read"),
        first_running
    );

    revert_after(&mut connection, AGENT_RUNS_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert agent runs again");
    assert_eq!(reverted.to_string(), AGENT_RUNS_VERSION);
    assert_eq!(user_table_names(&mut connection), before_tables);
    let retained: String =
        diesel::sql_query("SELECT path FROM recent_repository WHERE path = '/prior'")
            .get_result::<PathRow>(&mut connection)
            .expect("prior row retained")
            .path;
    assert_eq!(retained, "/prior");
}

#[derive(QueryableByName)]
struct PathRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    path: String,
}

#[test]
fn agent_run_input_migration_preserves_existing_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PRE_INPUT_VERSION);
    let first = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    let second = record(SECOND_MIGRATION_RUN_SEED, REPOSITORY, SECOND_MIGRATION_CREATED_AT_MS);
    seed_run_without_source_worktree(&mut connection, &first);
    seed_run_without_source_worktree(&mut connection, &second);
    let before_tables = user_table_names(&mut connection);
    assert!(!before_tables.is_empty());
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply input migration");
    assert_eq!(applied.to_string(), INPUT_VERSION);
    assert_eq!(user_table_names(&mut connection), before_tables);
    assert_input_schema_run(&mut connection, &first);
    assert_input_schema_run(&mut connection, &second);
    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    assert_eq!(
        AgentRunRepository::get(&mut connection, first.run.run_id).expect("first run"),
        settled_missing_source(first)
    );
    assert_eq!(
        AgentRunRepository::get(&mut connection, second.run.run_id).expect("second run"),
        settled_missing_source(second)
    );
}

#[test]
fn agent_run_unread_output_migration_preserves_existing_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, INPUT_VERSION);
    let run = record(FIRST_MIGRATION_RUN_SEED, REPOSITORY, FIRST_MIGRATION_CREATED_AT_MS);
    seed_run_without_source_worktree(&mut connection, &run);
    let before_tables = user_table_names(&mut connection);
    assert!(!before_tables.iter().any(|name| name == UNREAD_OUTPUT_TABLE));
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply unread output");
    assert_eq!(applied.to_string(), UNREAD_OUTPUT_VERSION);
    assert_eq!(
        user_table_names(&mut connection).len(),
        before_tables.len() + UNREAD_OUTPUT_TABLE_COUNT
    );
    assert!(user_table_names(&mut connection).iter().any(|name| name == UNREAD_OUTPUT_TABLE));
    assert_input_schema_run(&mut connection, &run);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply source worktree");
    assert_eq!(applied.to_string(), SOURCE_WORKTREE_VERSION);
    let applied = connection.run_next_migration(MIGRATIONS).expect("settle missing source");
    assert_eq!(applied.to_string(), SETTLEMENT_PREVIOUS_VERSION);
    let applied = connection.run_next_migration(MIGRATIONS).expect("correct queued state encoding");
    assert_eq!(applied.to_string(), SETTLEMENT_VERSION);
    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    assert_eq!(
        AgentRunRepository::get(&mut connection, run.run.run_id).expect("run"),
        settled_missing_source(run)
    );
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
    use store::sql_schema::{agent_run_unread_output, agent_runs};

    const OUTPUT_CAPACITY: usize = 1;
    const CONTENDERS: usize = 2;
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let records = [record(11, REPOSITORY, 110), record(12, OTHER_REPOSITORY, 120)];
    for record in &records {
        AgentRunRepository::insert(&mut connection, record).expect("queued run");
    }
    drop(connection);
    let path = sql_database_path(directory.path());
    let barrier = Arc::new(Barrier::new(CONTENDERS));
    let writers = records
        .into_iter()
        .map(|record| {
            let path = path.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let mut connection = open_migrated(&path).expect("writer opened");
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
    let mut connection = open_migrated(&path).expect("reopened store");
    let population: i64 =
        agent_runs::table.count().get_result(&mut connection).expect("run population");
    assert_eq!(population, CONTENDERS as i64);
    let reservations: i64 = agent_run_unread_output::table
        .count()
        .get_result(&mut connection)
        .expect("reservation population");
    assert_eq!(reservations, OUTPUT_CAPACITY as i64);
    assert_eq!(AgentRunRepository::unread_output_count(&mut connection).expect("unread count"), 0);
}

#[test]
fn agent_run_cas_rejects_stale_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(3, REPOSITORY, 30);
    AgentRunRepository::insert(&mut connection, &initial).expect("run inserted");
    drop(connection);

    let barrier = Arc::new(Barrier::new(2));
    let path = sql_database_path(directory.path());
    let writers = (0..2)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let path = path.clone();
            let initial = initial.clone();
            std::thread::spawn(move || {
                let mut connection = open_migrated(&path).expect("writer opened");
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

    let mut connection = open_migrated(&path).expect("reopened store");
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
    use store::sql_schema::agent_runs;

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

    diesel::update(agent_runs::table.filter(agent_runs::run_id.eq(initial.run.run_id.to_hex())))
        .set(agent_runs::failure_code.eq(Some("invalidRequest")))
        .execute(&mut reopened)
        .expect("legacy failure row");
    let legacy = AgentRunRepository::get(&mut reopened, initial.run.run_id).expect("legacy run");
    assert_eq!(legacy.run.failure, Some(RunFailure::InvalidRequest));

    diesel::update(agent_runs::table.filter(agent_runs::run_id.eq(initial.run.run_id.to_hex())))
        .set(agent_runs::failure_code.eq(Some("{")))
        .execute(&mut reopened)
        .expect("malformed failure row");
    assert!(matches!(
        AgentRunRepository::get(&mut reopened, initial.run.run_id),
        Err(Error::AgentRun { reason: AgentRunError::Persistence })
    ));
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
    use store::sql_schema::agent_runs;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    for (seed, timestamp) in [(4, 40), (5, 50), (6, 60)] {
        AgentRunRepository::insert(&mut connection, &record(seed, REPOSITORY, timestamp))
            .expect("page row inserted");
    }
    AgentRunRepository::insert(&mut connection, &record(7, OTHER_REPOSITORY, 70))
        .expect("other repository inserted");
    let population: i64 = agent_runs::table
        .filter(agent_runs::repository_id.eq(REPOSITORY))
        .count()
        .get_result(&mut connection)
        .expect("runtime population");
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
    let reconcile_population: i64 = agent_runs::table
        .filter(agent_runs::state.ne("completed"))
        .filter(agent_runs::state.ne("failed"))
        .filter(agent_runs::state.ne("cancelled"))
        .count()
        .get_result(&mut connection)
        .expect("reconcile population");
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
            Some(&"x".repeat(OVERSIZE_CURSOR_BYTES)),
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
            Some(&format!("+1:{}", AgentRunId::from_bytes([8; 16]))),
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

#[test]
fn agent_run_transition_refuses_missing_admission_step() {
    use store::sql_schema::agent_run_steps;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(10, REPOSITORY, 100);
    AgentRunRepository::insert(&mut connection, &initial).expect("run inserted");
    let removed = diesel::delete(
        agent_run_steps::table.filter(agent_run_steps::run_id.eq(initial.run.run_id.to_hex())),
    )
    .execute(&mut connection)
    .expect("admission step removed");
    assert_eq!(removed, 1);

    let (next, step) = advance(&initial, RunState::Preparing, RunStepKind::Admission, 2);
    assert!(matches!(
        AgentRunRepository::transition(
            &mut connection,
            initial.run.run_id,
            initial.run.revision,
            &next,
            &step,
        ),
        Err(Error::AgentRun { reason: AgentRunError::Persistence })
    ));
    assert_eq!(
        AgentRunRepository::get(&mut connection, initial.run.run_id).expect("row preserved"),
        initial
    );
}
