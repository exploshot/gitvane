use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel_migrations::MigrationHarness;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_history::{
    AgentRetentionPolicy, PoolHistoryRetentionSettings, PoolHistoryRetentionSweepStatus,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    LimitKind, LimitSignal, ModelLane, PositiveTimestamp, ResetTime,
};
use shared_types::model_pool_history::{ModelPoolLimitOutcome, ModelPoolObservability};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use store::{
    AGENT_RETENTION_BATCH_MAX, AccountRegistryMutation, DEFAULT_POOL_HISTORY_RETENTION,
    MAX_HISTORY_AGE_MS, MAX_POOL_BINDINGS, MAX_POOL_CAPACITY_SAMPLE_LIMIT, MAX_TERMINAL_RUNS,
    MIGRATIONS, ModelPoolBindingLane, PoolTransitionContext, open_app_sql_store,
};

use crate::sql_support::{
    expected_migration_versions, open_in, revert_after, scratch, user_table_names,
};

fn close_owner(store: &store::SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");
}

const ACCOUNT_IDS: [&str; 3] = [
    "00000000-0000-0000-0000-000000000001",
    "00000000-0000-0000-0000-000000000002",
    "00000000-0000-0000-0000-000000000003",
];
const RUN_SEED: u8 = 61;
const OBSERVED_AT_MS: i64 = 10_000;
const RESET_AT_MS: i64 = 20_000;
const SAMPLE_LIMIT: u32 = 2;
const EXPIRED_SAMPLE_FULL_BATCHES: u32 = 3;
const EXPIRED_SAMPLE_REMAINDER: u32 = 7;
const MODEL: &str = "claude-sonnet";
const VERSION: &str = "2.1";
const SECRET: &str = "keychain:private-profile-secret";
const PROFILE_CONTENT: &str = "private-profile-directory-content";
const SUBSCRIPTION_GENERATION: u64 = 1;
const API_KEY_GENERATION: u64 = 2;
const CREDENTIAL_BINDINGS: usize = 2;
const EXPECTED_BINDINGS: usize = 3;
const EXPECTED_REQUEUES: usize = 2;
const PREVIOUS_MIGRATION: &str = "00000000000083";
const MODEL_POOL_MIGRATION: &str = "00000000000084";
const NEW_TABLES: usize = 2;
const BINDING_COLUMNS: usize = 13;
const CAPACITY_COLUMNS: usize = 4;
const INVALID_POOL_CASES: usize = 7;
const PAGED_BINDING_COUNT: usize = 257;
const OUTCOME_BINDING_COUNT: usize = 4;
const UNLIMITED_TIMED_BINDINGS: usize = PAGED_BINDING_COUNT;
const BATCHED_LIMIT_BINDINGS: usize = 3;
const BATCHED_OBSERVABILITY_QUERIES: u64 = 7;
const STEPS_PER_LIMIT: usize = 2;
const NEXT_ATTEMPT: i64 = 1;
const BINDING_TIME_STEP_MS: i64 = 3;
const BINDING_RELEASE_OFFSET_MS: i64 = 1;
const TRANSITION_OFFSET_MS: i64 = 1;
const FIRST_GENERATION: i64 = 1;
const FIRST_STEP_SEQUENCE: i64 = 1;
const CONFIGURED_RUN_AGE_MS: i64 = 20_000;
const CONFIGURED_BINDING_AGE_MS: i64 = 5;
const CONFIGURED_BINDING_COUNT: u32 = 2;
const CONFIGURED_SAMPLE_COUNT: u32 = 2;
const CONFIGURED_NOW_MS: i64 = 20_000;
const LEASE_GENERATION: i64 = 1;
const EXPECTED_SINGLE_ROW_COUNT: i64 = 1;
const BINDING_TIMES: [i64; 4] = [19_990, 19_991, 19_992, 19_999];
const ACTIVE_RUN_SEED: u8 = 62;
const RECENT_RUN_SEED: u8 = 63;
const COUNT_RUN_SEED: u8 = 64;
const INVALID_RETENTION_CASE_COUNT: usize = 10;
const RETENTION_PREVIOUS_MIGRATION: &str = "00000000000086";
const RETENTION_MIGRATION: &str = "00000000000089";
const PRECEDING_MIGRATIONS: [&str; 2] = ["00000000000087", "00000000000088"];
const RUN_BINDING_BATCH_LIMIT: u32 = 2;
const RUN_BINDING_HISTORY_COUNT: i64 = 5;
const RUN_LIMIT_BEFORE_DECREASE: u32 = 2;
const RUN_LIMIT_AFTER_DECREASE: u32 = 1;
const MISSING_RUN_SEED: u8 = 65;
const MISSING_RUN_BINDING_COUNT: i64 = 3;
const MISSING_RUN_STALE_BINDINGS: i64 = 2;
const MISSING_RUN_RETAINED_COUNT: u32 = 1;
const MISSING_RUN_BATCH_LIMIT: u32 = 1;
const MISSING_RUN_RELEASED_AT_MS: i64 = CONFIGURED_NOW_MS + 1;
const MISSING_RUN_PRUNE_AT_MS: i64 = MISSING_RUN_RELEASED_AT_MS + CONFIGURED_BINDING_AGE_MS + 1;
const SWEEP_FAILURE_REASON: &str = "retention_failure";

#[test]
fn pending_pool_history_retention_generation_is_available_after_reopen() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let settings = store.load_pool_history_retention().expect("default settings");
    let (_, generation) = store.begin_pool_history_retention_sweep(settings).expect("start sweep");
    close_owner(&store);

    let reopened = open_app_sql_store(directory.path()).expect("reopened store");
    assert_eq!(
        reopened.pending_pool_history_retention_generation().expect("pending generation"),
        Some(generation)
    );
    reopened
        .finish_pool_history_retention_sweep(generation, PoolHistoryRetentionSweepStatus::Completed)
        .expect("finish sweep");
    assert_eq!(
        reopened.pending_pool_history_retention_generation().expect("finished generation"),
        None
    );
}

#[test]
fn terminal_pool_history_retention_status_ignores_late_recovery_writes() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let settings = store.load_pool_history_retention().expect("settings");
    let (_, completed_generation) =
        store.begin_pool_history_retention_sweep(settings).expect("completed generation");
    store
        .finish_pool_history_retention_sweep(
            completed_generation,
            PoolHistoryRetentionSweepStatus::Completed,
        )
        .expect("peer completion");
    store
        .finish_pending_pool_history_retention_sweep(
            completed_generation,
            PoolHistoryRetentionSweepStatus::Failed { reason: SWEEP_FAILURE_REASON.to_owned() },
        )
        .expect("late recovery failure");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("completed outcome").sweep,
        PoolHistoryRetentionSweepStatus::Completed
    );

    let (_, failed_generation) =
        store.begin_pool_history_retention_sweep(settings).expect("failed generation");
    let failure =
        PoolHistoryRetentionSweepStatus::Failed { reason: SWEEP_FAILURE_REASON.to_owned() };
    store
        .finish_pool_history_retention_sweep(failed_generation, failure.clone())
        .expect("peer failure");
    store
        .finish_pending_pool_history_retention_sweep(
            failed_generation,
            PoolHistoryRetentionSweepStatus::Completed,
        )
        .expect("late recovery completion");
    assert_eq!(store.load_pool_history_retention_outcome().expect("failed outcome").sweep, failure);
    assert_eq!(
        store.pending_pool_history_retention_generation().expect("terminal generation"),
        None
    );
}

#[test]
fn initiating_pool_history_retention_status_overrides_peer_recovery() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let settings = store.load_pool_history_retention().expect("settings");
    let (_, generation) = store.begin_pool_history_retention_sweep(settings).expect("start sweep");
    store
        .finish_pending_pool_history_retention_sweep(
            generation,
            PoolHistoryRetentionSweepStatus::Completed,
        )
        .expect("peer completion");
    let failure =
        PoolHistoryRetentionSweepStatus::Failed { reason: SWEEP_FAILURE_REASON.to_owned() };
    store
        .finish_pool_history_retention_sweep(generation, failure.clone())
        .expect("initiating failure");
    assert_eq!(store.load_pool_history_retention_outcome().expect("failed outcome").sweep, failure);

    let (_, generation) = store.begin_pool_history_retention_sweep(settings).expect("next sweep");
    store.finish_pending_pool_history_retention_sweep(generation, failure).expect("peer failure");
    store
        .finish_pool_history_retention_sweep(generation, PoolHistoryRetentionSweepStatus::Completed)
        .expect("initiating completion");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("completed outcome").sweep,
        PoolHistoryRetentionSweepStatus::Completed
    );
}

#[test]
fn pool_history_retention_sweep_status_survives_reopen_and_rejects_stale_completion() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let settings = store.load_pool_history_retention().expect("default settings");
    let (_, first) = store.begin_pool_history_retention_sweep(settings).expect("first sweep");
    close_owner(&store);

    let store = open_app_sql_store(directory.path()).expect("reopened store");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("pending outcome").sweep,
        PoolHistoryRetentionSweepStatus::Pending
    );
    let failure = PoolHistoryRetentionSweepStatus::Failed { reason: "storage_unavailable".into() };
    store.finish_pool_history_retention_sweep(first, failure.clone()).expect("failed sweep");
    close_owner(&store);

    let store = open_app_sql_store(directory.path()).expect("reopened failed store");
    assert_eq!(store.load_pool_history_retention_outcome().expect("failed outcome").sweep, failure);
    let (_, second) = store.begin_pool_history_retention_sweep(settings).expect("second sweep");
    assert!(second > first);
    assert!(matches!(
        store
            .finish_pool_history_retention_sweep(first, PoolHistoryRetentionSweepStatus::Completed),
        Err(shared_errors::Error::AgentHistory {
            reason: shared_errors::AgentHistoryRejection::StorageUnavailable
        })
    ));
    store
        .finish_pending_pool_history_retention_sweep(
            first,
            PoolHistoryRetentionSweepStatus::Completed,
        )
        .expect("stale recovery ignored");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("new pending outcome").sweep,
        PoolHistoryRetentionSweepStatus::Pending
    );
    store
        .finish_pool_history_retention_sweep(second, PoolHistoryRetentionSweepStatus::Completed)
        .expect("completed sweep");
    close_owner(&store);

    let store = open_app_sql_store(directory.path()).expect("reopened completed store");
    assert_eq!(
        store.load_pool_history_retention_outcome().expect("completed outcome").sweep,
        PoolHistoryRetentionSweepStatus::Completed
    );
}

fn configured_settings() -> PoolHistoryRetentionSettings {
    PoolHistoryRetentionSettings {
        terminal_run_age_ms: CONFIGURED_RUN_AGE_MS,
        max_terminal_runs: 10,
        binding_age_ms: Some(CONFIGURED_BINDING_AGE_MS),
        max_bindings: Some(CONFIGURED_BINDING_COUNT),
        capacity_sample_limit: CONFIGURED_SAMPLE_COUNT,
    }
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct GenerationRow {
    #[diesel(sql_type = BigInt)]
    generation: i64,
}

#[derive(QueryableByName)]
struct TextRow {
    #[diesel(sql_type = Text)]
    text: String,
}

#[derive(QueryableByName)]
struct NullableTextRow {
    #[diesel(sql_type = Nullable<Text>)]
    text: Option<String>,
}

fn quoted_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn account(raw: &str) -> AccountId {
    AccountId::try_from(raw.to_owned()).expect("account id")
}

fn state(active: Option<(usize, u64)>, cooling: &[usize], run: AgentRunId) -> String {
    let accounts: Vec<_> = ACCOUNT_IDS.iter().enumerate().map(|(index, id)| {
        serde_json::json!({
            "account": { "id": id, "concurrency_cap": 1 },
            "held": usize::from(active.is_some_and(|(selected, _)| selected == index)),
            "enabled": true,
            "cooling": cooling.contains(&index).then_some(serde_json::json!({"Stated": RESET_AT_MS}))
        })
    }).collect();
    let mut leases = serde_json::Map::new();
    if let Some((index, generation)) = active {
        leases.insert(
            run.to_hex(),
            serde_json::json!({
                "account_id": ACCOUNT_IDS[index], "generation": generation
            }),
        );
    }
    serde_json::json!({ "accounts": accounts, "leases": leases }).to_string()
}

fn context(at_ms: i64, signal: Option<LimitSignal>, model: Option<&str>) -> PoolTransitionContext {
    PoolTransitionContext {
        observed_at_ms: at_ms,
        model: model.map(str::to_owned),
        signal,
        max_capacity_samples: SAMPLE_LIMIT,
    }
}

fn seed_run(connection: &mut diesel::SqliteConnection, run: AgentRunId) {
    diesel::sql_query(
        "INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, 'group', 'repository', 'local_task', 'task', 'queued', 'direct_process', 0, 0, 'none', ?, ?)",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(OBSERVED_AT_MS)
    .bind::<BigInt, _>(OBSERVED_AT_MS)
    .execute(connection)
    .expect("seed run");
}

fn seed_active_binding_history(connection: &mut diesel::SqliteConnection, run: AgentRunId) {
    seed_run(connection, run);
    for (generation, released_at_ms) in [
        (LEASE_GENERATION, Some(BINDING_TIMES[0])),
        (LEASE_GENERATION + 1, Some(BINDING_TIMES[3])),
        (LEASE_GENERATION + 2, None),
    ] {
        diesel::sql_query("INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms) VALUES (?, ?, ?, ?, ?)")
            .bind::<Text, _>(run.to_hex())
            .bind::<BigInt, _>(generation)
            .bind::<Text, _>(ACCOUNT_IDS[0])
            .bind::<BigInt, _>(BINDING_TIMES[0] - 1)
            .bind::<Nullable<BigInt>, _>(released_at_ms)
            .execute(connection)
            .expect("active binding history");
    }
}

fn assert_recent_and_live_bindings(connection: &mut diesel::SqliteConnection, run: AgentRunId) {
    let bindings: Vec<GenerationRow> = diesel::sql_query(
        "SELECT generation FROM model_pool_bindings WHERE run_id = ? ORDER BY generation",
    )
    .bind::<Text, _>(run.to_hex())
    .load(connection)
    .expect("remaining active bindings");
    assert_eq!(
        bindings.into_iter().map(|binding| binding.generation).collect::<Vec<_>>(),
        [LEASE_GENERATION + 1, LEASE_GENERATION + 2]
    );
}

fn assert_missing_run_bindings_pruned_in_batches(settings: PoolHistoryRetentionSettings) {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let missing = AgentRunId::from_bytes([MISSING_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    for (generation, released_at_ms) in [
        (LEASE_GENERATION, BINDING_TIMES[0]),
        (LEASE_GENERATION + 1, BINDING_TIMES[1]),
        (LEASE_GENERATION + 2, BINDING_TIMES[3]),
    ] {
        diesel::sql_query("INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms) VALUES (?, ?, ?, ?, ?)")
            .bind::<Text, _>(missing.to_hex())
            .bind::<BigInt, _>(generation)
            .bind::<Text, _>(ACCOUNT_IDS[0])
            .bind::<BigInt, _>(OBSERVED_AT_MS)
            .bind::<BigInt, _>(released_at_ms)
            .execute(&mut connection)
            .expect("binding without run");
    }
    let seeded: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(missing.to_hex())
            .get_result(&mut connection)
            .expect("seeded binding count");
    assert_eq!(seeded.count, MISSING_RUN_BINDING_COUNT);
    let runs: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(missing.to_hex())
            .get_result(&mut connection)
            .expect("missing run count");
    assert_eq!(runs.count, 0);
    drop(connection);
    store.set_pool_history_retention(settings).expect("retention settings");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    for removed in 1..=MISSING_RUN_STALE_BINDINGS {
        let sweep = runtime
            .block_on(store.sweep_configured_agent_retention(
                directory.path(),
                CONFIGURED_NOW_MS,
                MISSING_RUN_BATCH_LIMIT,
            ))
            .expect("missing run binding sweep");
        assert_eq!(sweep.removed_runs, 0);
        assert_eq!(sweep.has_more, removed < MISSING_RUN_STALE_BINDINGS);
        let mut connection = open_in(directory.path());
        let remaining: Vec<GenerationRow> = diesel::sql_query(
            "SELECT generation FROM model_pool_bindings WHERE run_id = ? ORDER BY generation",
        )
        .bind::<Text, _>(missing.to_hex())
        .load(&mut connection)
        .expect("remaining missing run bindings");
        assert_eq!(remaining.len() as i64, MISSING_RUN_BINDING_COUNT - removed);
        assert_eq!(remaining[0].generation, LEASE_GENERATION + removed);
    }
}

fn apply_retention_migration<S: MigrationSource<diesel::sqlite::Sqlite>>(
    connection: &mut diesel::SqliteConnection,
    migrations: impl Fn() -> S,
) {
    let pending = connection.pending_migrations(migrations()).expect("pending migrations");
    let pending_versions: Vec<String> =
        pending.iter().map(|migration| migration.name().version().to_string()).collect();
    assert!(!pending_versions.is_empty());
    assert!(pending_versions.iter().any(|version| version == RETENTION_MIGRATION));
    for version in pending_versions.iter().filter(|version| version.as_str() < RETENTION_MIGRATION)
    {
        let applied = connection.run_next_migration(migrations()).expect("preceding migration");
        assert_eq!(applied.to_string(), *version);
    }
    let before = user_table_names(connection);
    assert!(!before.is_empty());
    let applied = connection.run_next_migration(migrations()).expect("retention migration");
    assert_eq!(applied.to_string(), RETENTION_MIGRATION);
    let after = user_table_names(connection);
    assert_eq!(after.len(), before.len() + 1);
}

#[test]
fn persisted_pool_limits_identify_only_the_transitions_that_requeued_the_run() {
    let directory = scratch();
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    let limits = [
        (1_i64, "rate", OBSERVED_AT_MS + 1),
        (2_i64, "spend_cap", OBSERVED_AT_MS + 3),
        (3_i64, "quota", OBSERVED_AT_MS + 5),
        (4_i64, "rate", OBSERVED_AT_MS + 8),
    ];
    assert_eq!(limits.len(), OUTCOME_BINDING_COUNT);
    for (generation, kind, released_at_ms) in limits {
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms, limit_kind, limit_source, reset_kind) VALUES (?, ?, ?, ?, ?, ?, ?, 'absent')",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<BigInt, _>(generation)
        .bind::<Text, _>(ACCOUNT_IDS[(generation as usize - 1) % ACCOUNT_IDS.len()])
        .bind::<BigInt, _>(released_at_ms - 1)
        .bind::<BigInt, _>(released_at_ms)
        .bind::<Text, _>(kind)
        .bind::<Text, _>("vendor_limit")
        .execute(&mut connection)
        .expect("binding");
    }
    let steps = [
        (1_i64, OBSERVED_AT_MS, "running", "runnerStart", 1_i64),
        (2_i64, OBSERVED_AT_MS + 2, "queued", "reconcile", 2_i64),
        (3_i64, OBSERVED_AT_MS + 2, "running", "runnerStart", 2_i64),
        (4_i64, OBSERVED_AT_MS + 4, "queued", "reconcile", 3_i64),
        (5_i64, OBSERVED_AT_MS + 4, "running", "runnerStart", 3_i64),
        (6_i64, OBSERVED_AT_MS + 6, "waitingForAccount", "reconcile", 3_i64),
        (7_i64, OBSERVED_AT_MS + 7, "queued", "reconcile", 4_i64),
        (8_i64, OBSERVED_AT_MS + 7, "running", "runnerStart", 4_i64),
        (9_i64, OBSERVED_AT_MS + 9, "completed", "guestExit", 4_i64),
    ];
    assert_eq!(steps.len(), OUTCOME_BINDING_COUNT * 2 + 1);
    for (sequence, at_ms, state, kind, attempt) in steps {
        diesel::sql_query(
            "INSERT INTO agent_run_steps (run_id, sequence, attempt, revision, run_state, kind, state, started_at_ms, finished_at_ms) VALUES (?, ?, ?, ?, ?, ?, 'succeeded', ?, ?)",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<BigInt, _>(sequence)
        .bind::<BigInt, _>(attempt)
        .bind::<BigInt, _>(sequence)
        .bind::<Text, _>(state)
        .bind::<Text, _>(kind)
        .bind::<BigInt, _>(at_ms)
        .bind::<BigInt, _>(at_ms)
        .execute(&mut connection)
        .expect("step");
    }
    drop(connection);
    close_owner(&store);
    let reopened = open_app_sql_store(directory.path()).expect("reopened store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let view = runtime
        .block_on(reopened.get_model_pool_observability(run, OBSERVED_AT_MS + 10))
        .expect("observability");
    let ModelPoolObservability::Available { bindings, .. } = view else {
        panic!("history unavailable");
    };
    assert_eq!(bindings.len(), OUTCOME_BINDING_COUNT);
    assert_eq!(bindings[0].limit_outcome, Some(ModelPoolLimitOutcome::Requeued));
    assert_eq!(bindings[1].limit_outcome, Some(ModelPoolLimitOutcome::Requeued));
    assert_eq!(bindings[2].limit_outcome, Some(ModelPoolLimitOutcome::WaitingForAccount));
    assert_eq!(bindings[3].limit_outcome, None);
    assert_eq!(bindings[0].limit_signal.as_ref().map(LimitSignal::kind), Some(LimitKind::Rate));
    assert_eq!(bindings[1].limit_signal.as_ref().map(LimitSignal::kind), Some(LimitKind::SpendCap));
}

#[test]
fn observability_batches_limit_steps_and_skips_unlimited_bindings() {
    let directory = scratch();
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    let binding_count = UNLIMITED_TIMED_BINDINGS + BATCHED_LIMIT_BINDINGS;
    for index in 0..binding_count {
        let generation = FIRST_GENERATION + index as i64;
        let taken_at_ms = OBSERVED_AT_MS + generation * BINDING_TIME_STEP_MS;
        let released_at_ms = taken_at_ms + BINDING_RELEASE_OFFSET_MS;
        let limit_kind = (index >= UNLIMITED_TIMED_BINDINGS).then_some("rate");
        let limit_source = limit_kind.map(|_| "vendor_limit");
        let reset_kind = limit_kind.map(|_| "absent");
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms, limit_kind, limit_source, reset_kind) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<BigInt, _>(generation)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .bind::<BigInt, _>(taken_at_ms)
        .bind::<BigInt, _>(released_at_ms)
        .bind::<diesel::sql_types::Nullable<Text>, _>(limit_kind)
        .bind::<diesel::sql_types::Nullable<Text>, _>(limit_source)
        .bind::<diesel::sql_types::Nullable<Text>, _>(reset_kind)
        .execute(&mut connection)
        .expect("binding");
        if index < UNLIMITED_TIMED_BINDINGS {
            continue;
        }
        let limit_index = index - UNLIMITED_TIMED_BINDINGS;
        let runner_sequence = FIRST_STEP_SEQUENCE + (limit_index * STEPS_PER_LIMIT) as i64;
        let runner_attempt = FIRST_GENERATION + limit_index as i64;
        let steps = [
            (runner_sequence, runner_attempt, "running", "runnerStart", taken_at_ms),
            (
                runner_sequence + FIRST_STEP_SEQUENCE,
                runner_attempt + NEXT_ATTEMPT,
                "queued",
                "reconcile",
                released_at_ms + TRANSITION_OFFSET_MS,
            ),
        ];
        for (sequence, attempt, state, kind, at_ms) in steps {
            diesel::sql_query(
                "INSERT INTO agent_run_steps (run_id, sequence, attempt, revision, run_state, kind, state, started_at_ms, finished_at_ms) VALUES (?, ?, ?, ?, ?, ?, 'succeeded', ?, ?)",
            )
            .bind::<Text, _>(run.to_hex())
            .bind::<BigInt, _>(sequence)
            .bind::<BigInt, _>(attempt)
            .bind::<BigInt, _>(sequence)
            .bind::<Text, _>(state)
            .bind::<Text, _>(kind)
            .bind::<BigInt, _>(at_ms)
            .bind::<BigInt, _>(at_ms)
            .execute(&mut connection)
            .expect("step");
        }
    }
    drop(connection);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let counter = Arc::new(AtomicU64::new(0));
    runtime.block_on(store.install_query_counter(Arc::clone(&counter))).expect("query counter");
    let view = runtime
        .block_on(store.get_model_pool_observability(run, RESET_AT_MS))
        .expect("observability");
    let ModelPoolObservability::Available { bindings, .. } = view else {
        panic!("history unavailable");
    };
    assert_eq!(bindings.len(), binding_count);
    assert!(
        bindings
            .iter()
            .take(UNLIMITED_TIMED_BINDINGS)
            .all(|binding| { binding.limit_signal.is_none() && binding.limit_outcome.is_none() })
    );
    assert!(
        bindings
            .iter()
            .skip(UNLIMITED_TIMED_BINDINGS)
            .all(|binding| { binding.limit_outcome == Some(ModelPoolLimitOutcome::Requeued) })
    );
    assert!(counter.load(Ordering::SeqCst) <= BATCHED_OBSERVABILITY_QUERIES);
}

#[test]
fn migration_84_adds_pool_history_without_changing_existing_runs() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_MIGRATION);
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    seed_run(&mut connection, run);
    let legacy = state(Some((0, 1)), &[], run);
    diesel::sql_query(
        "INSERT INTO model_account_pool_state (record_key, state_json) VALUES (1, ?)",
    )
    .bind::<Text, _>(legacy)
    .execute(&mut connection)
    .expect("existing pool lease");
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    let applied = connection.run_next_migration(MIGRATIONS).expect("migration");
    assert_eq!(applied.to_string(), MODEL_POOL_MIGRATION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() + NEW_TABLES);
    let backfilled: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND taken_at_ms IS NULL AND model IS NULL",
    )
    .bind::<Text, _>(run.to_hex())
    .get_result(&mut connection)
    .expect("backfilled lease");
    assert_eq!(backfilled.count, 1);
    let count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("existing run");
    assert_eq!(count.count, 1);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert");
    assert_eq!(reverted.to_string(), MODEL_POOL_MIGRATION);
    assert_eq!(user_table_names(&mut connection), before);
}

#[test]
fn migration_84_binding_without_run_is_pruned_after_lease_release() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_MIGRATION);
    let missing = AgentRunId::from_bytes([MISSING_RUN_SEED; 16]);
    let legacy = state(Some((0, 1)), &[], missing);
    diesel::sql_query(
        "INSERT INTO model_account_pool_state (record_key, state_json) VALUES (1, ?)",
    )
    .bind::<Text, _>(&legacy)
    .execute(&mut connection)
    .expect("pool lease without run");
    let applied = connection.run_next_migration(MIGRATIONS).expect("migration");
    assert_eq!(applied.to_string(), MODEL_POOL_MIGRATION);
    let backfilled: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND released_at_ms IS NULL",
    )
    .bind::<Text, _>(missing.to_hex())
    .get_result(&mut connection)
    .expect("backfilled binding without run");
    assert_eq!(backfilled.count, EXPECTED_SINGLE_ROW_COUNT);
    let runs: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(missing.to_hex())
            .get_result(&mut connection)
            .expect("missing run count");
    assert_eq!(runs.count, 0);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    store.set_pool_history_retention(configured_settings()).expect("retention settings");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let held = runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            OBSERVED_AT_MS,
            MISSING_RUN_BATCH_LIMIT,
        ))
        .expect("held migrated binding sweep");
    assert_eq!(held.removed_runs, 0);
    let mut connection = open_in(directory.path());
    let retained: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND released_at_ms IS NULL",
    )
    .bind::<Text, _>(missing.to_hex())
    .get_result(&mut connection)
    .expect("held migrated binding");
    assert_eq!(retained.count, EXPECTED_SINGLE_ROW_COUNT);
    drop(connection);
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(legacy),
                state(None, &[], missing),
                Some(context(OBSERVED_AT_MS, None, None)),
            )
            .expect("release migrated lease")
    );
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            OBSERVED_AT_MS + CONFIGURED_BINDING_AGE_MS + 1,
            MISSING_RUN_BATCH_LIMIT,
        ))
        .expect("migrated binding sweep");
    assert_eq!(sweep.removed_runs, 0);
    assert!(!sweep.has_more);
    let mut connection = open_in(directory.path());
    let remaining: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(missing.to_hex())
            .get_result(&mut connection)
            .expect("remaining migrated bindings");
    assert_eq!(remaining.count, 0);
}

#[test]
fn migration_89_adds_retention_setting_without_changing_existing_history() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, RETENTION_PREVIOUS_MIGRATION);
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    seed_run(&mut connection, run);
    apply_retention_migration(&mut connection, || MIGRATIONS);
    let runs: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("existing history");
    assert_eq!(runs.count, 1);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    assert_eq!(
        store.load_pool_history_retention().expect("default"),
        DEFAULT_POOL_HISTORY_RETENTION
    );
}

#[test]
fn migration_89_follows_bus_retention_and_session_inboxes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, RETENTION_PREVIOUS_MIGRATION);
    let pending = connection.pending_migrations(MIGRATIONS).expect("pending migrations");
    let versions: Vec<String> =
        pending.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected: Vec<String> = PRECEDING_MIGRATIONS
        .into_iter()
        .chain(std::iter::once(RETENTION_MIGRATION))
        .map(str::to_owned)
        .collect();
    assert!(versions.starts_with(&expected));
    let expected_pending: Vec<String> = expected_migration_versions()
        .into_iter()
        .filter(|version| version.as_str() > RETENTION_PREVIOUS_MIGRATION)
        .collect();
    assert_eq!(versions, expected_pending);
    apply_retention_migration(&mut connection, || MIGRATIONS);
}

#[test]
fn migration_84_rejects_invalid_pool_json_and_lease_fields() {
    let invalid_states = [
        "not json",
        r#"{"accounts":[],"leases":null}"#,
        r#"{"accounts":[],"leases":{"run":{"generation":1,"account_id":"00000000-0000-0000-0000-000000000001"}}}"#,
        r#"{"accounts":[],"leases":{"00000000000000000000000000000001":{"generation":"1","account_id":"00000000-0000-0000-0000-000000000001"}}}"#,
        r#"{"accounts":[],"leases":{"00000000000000000000000000000001":{"generation":0,"account_id":"00000000-0000-0000-0000-000000000001"}}}"#,
        r#"{"accounts":[],"leases":{"00000000000000000000000000000001":{"generation":1,"account_id":123}}}"#,
        r#"{"accounts":[],"leases":{"00000000000000000000000000000001":{"generation":1,"account_id":"invalid"}}}"#,
    ];
    assert_eq!(invalid_states.len(), INVALID_POOL_CASES);
    for state_json in invalid_states {
        let directory = scratch();
        let mut connection = open_in(directory.path());
        revert_after(&mut connection, PREVIOUS_MIGRATION);
        diesel::sql_query(
            "INSERT INTO model_account_pool_state (record_key, state_json) VALUES (1, ?)",
        )
        .bind::<Text, _>(state_json)
        .execute(&mut connection)
        .expect("legacy state");
        assert!(connection.run_next_migration(MIGRATIONS).is_err(), "accepted {state_json}");
    }
}

#[test]
fn observability_reads_bindings_beyond_one_batch() {
    let directory = scratch();
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    for generation in 1..=PAGED_BINDING_COUNT {
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id) VALUES (?, ?, ?)",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<BigInt, _>(generation as i64)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .execute(&mut connection)
        .expect("binding");
    }
    drop(connection);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let view = runtime
        .block_on(store.get_model_pool_observability(run, OBSERVED_AT_MS))
        .expect("observability");
    let ModelPoolObservability::Available { bindings, accounts, .. } = view else {
        panic!("history unavailable");
    };
    assert_eq!(bindings.len(), PAGED_BINDING_COUNT);
    assert_eq!(bindings.first().map(|binding| binding.generation), Some(1));
    assert_eq!(bindings.last().map(|binding| binding.generation), Some(PAGED_BINDING_COUNT as u64));
    assert_eq!(accounts.len(), 1);
}

#[test]
fn two_requeues_read_back_as_one_package_with_three_bindings_after_restart() {
    let directory = scratch();
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let store = open_app_sql_store(directory.path()).expect("store");
    let (_, mut revision) = store.load_configured_account_registry_revision().expect("registry");
    for (index, id) in ACCOUNT_IDS.iter().enumerate() {
        let credential = if index == 0 {
            AccountCredentialReference::ApiKey { handle: SECRET.to_owned() }
        } else {
            AccountCredentialReference::SubscriptionProfile
        };
        revision = store
            .mutate_configured_account_registry(
                revision,
                AccountRegistryMutation::Add(AccountProfile {
                    id: account(id),
                    tool: AccountToolKind::ClaudeCode,
                    label: format!("account {index}"),
                    credential,
                    enabled: true,
                    concurrency_cap: 1,
                    created_at_unix_seconds: 1,
                    updated_at_unix_seconds: 1,
                }),
            )
            .expect("add account")
            .1;
    }
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    drop(connection);
    let mut previous = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, previous.clone()).expect("initial state"));
    let signals = [LimitKind::Rate, LimitKind::SpendCap];
    for index in 0..EXPECTED_BINDINGS {
        let next = state(Some((index, (index + 1) as u64)), &(0..index).collect::<Vec<_>>(), run);
        let signal = if index == 0 {
            None
        } else {
            Some(
                LimitSignal::new(
                    signals[index - 1],
                    ResetTime::Stated {
                        at_ms: PositiveTimestamp::new(RESET_AT_MS).expect("reset"),
                    },
                    "vendor_limit".to_owned(),
                )
                .expect("signal"),
            )
        };
        assert!(
            store
                .compare_model_account_pool_state_observed(
                    Some(previous),
                    next.clone(),
                    Some(context(OBSERVED_AT_MS + index as i64, signal, Some(MODEL))),
                )
                .expect("transition")
        );
        store
            .annotate_model_pool_binding(
                run,
                (index + 1) as u64,
                account(ACCOUNT_IDS[index]),
                ModelPoolBindingLane {
                    lane: ModelLane::SubscriptionCli,
                    vendor: "anthropic".to_owned(),
                    model: MODEL.to_owned(),
                    version: VERSION.to_owned(),
                },
            )
            .expect("lane");
        previous = next;
    }
    close_owner(&store);
    let reopened = open_app_sql_store(directory.path()).expect("reopened store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let view = runtime
        .block_on(reopened.get_model_pool_observability(run, OBSERVED_AT_MS + 3))
        .expect("read history");
    let ModelPoolObservability::Available { bindings, accounts, capacity } = view else {
        panic!("history unavailable");
    };
    assert_eq!(bindings.len(), EXPECTED_BINDINGS);
    assert_eq!(
        bindings.iter().filter(|binding| binding.limit_signal.is_some()).count(),
        EXPECTED_REQUEUES
    );
    assert_eq!(bindings[0].limit_signal.as_ref().map(LimitSignal::kind), Some(LimitKind::Rate));
    assert_eq!(bindings[1].limit_signal.as_ref().map(LimitSignal::source), Some("vendor_limit"));
    assert_eq!(
        bindings
            .iter()
            .map(|binding| binding.account_id.clone())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        EXPECTED_BINDINGS
    );
    assert_eq!(accounts.len(), EXPECTED_BINDINGS);
    assert!(accounts.iter().all(|account| account.lease_count == 1));
    assert_eq!(accounts[0].rate_failures, 1);
    assert_eq!(accounts[1].spend_cap_failures, 1);
    assert_eq!(accounts[0].observed_reset_at_ms, Some(RESET_AT_MS));
    assert_eq!(capacity.len(), SAMPLE_LIMIT as usize);
    assert_eq!(capacity[0].eligible_slots, 0);
    assert_eq!(capacity[0].cooling_slots, SAMPLE_LIMIT);
    let mut connection = open_in(directory.path());
    let columns: Vec<TextRow> =
        diesel::sql_query("SELECT name AS text FROM pragma_table_info('model_pool_bindings')")
            .load(&mut connection)
            .expect("columns");
    assert_eq!(columns.len(), BINDING_COLUMNS);
    let expected = [
        "run_id",
        "generation",
        "account_id",
        "model",
        "lane",
        "vendor",
        "version",
        "taken_at_ms",
        "released_at_ms",
        "limit_kind",
        "limit_source",
        "reset_kind",
        "reset_at_ms",
    ];
    assert_eq!(columns.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(), expected);
    diesel::sql_query(
        "UPDATE agent_runs SET state = 'completed', updated_at_ms = ? WHERE run_id = ?",
    )
    .bind::<BigInt, _>(OBSERVED_AT_MS)
    .bind::<Text, _>(run.to_hex())
    .execute(&mut connection)
    .expect("terminal run");
    drop(connection);
    assert!(
        reopened
            .compare_model_account_pool_state_observed(
                Some(previous),
                state(None, &[], run),
                Some(context(OBSERVED_AT_MS + EXPECTED_BINDINGS as i64, None, None)),
            )
            .expect("release final binding")
    );
    let swept = runtime
        .block_on(reopened.sweep_agent_retention(
            directory.path(),
            AgentRetentionPolicy { terminal_run_age_ms: 1, max_terminal_runs: 1 },
            RESET_AT_MS,
            10,
        ))
        .expect("history retention");
    assert_eq!(swept.removed_runs, 1);
    let mut connection = open_in(directory.path());
    let remaining: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("remaining bindings");
    assert_eq!(remaining.count, 0);
}

#[test]
fn pool_history_persisted_shape_excludes_credentials() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let subscription = AccountProfile {
        id: account(ACCOUNT_IDS[0]),
        tool: AccountToolKind::ClaudeCode,
        label: PROFILE_CONTENT.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    };
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    let revision = store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(subscription))
        .expect("add subscription account")
        .1;
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(AccountProfile {
                id: account(ACCOUNT_IDS[1]),
                tool: AccountToolKind::ClaudeCode,
                label: "api key account".to_owned(),
                credential: AccountCredentialReference::ApiKey { handle: SECRET.to_owned() },
                enabled: true,
                concurrency_cap: 1,
                created_at_unix_seconds: 1,
                updated_at_unix_seconds: 1,
            }),
        )
        .expect("add account");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    drop(connection);
    let initial = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, initial.clone()).expect("initial state"));
    let active = state(Some((0, SUBSCRIPTION_GENERATION)), &[], run);
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(initial),
                active.clone(),
                Some(context(OBSERVED_AT_MS, None, Some(MODEL))),
            )
            .expect("lease")
    );
    store
        .annotate_model_pool_binding(
            run,
            SUBSCRIPTION_GENERATION,
            account(ACCOUNT_IDS[0]),
            ModelPoolBindingLane {
                lane: ModelLane::SubscriptionCli,
                vendor: "anthropic".to_owned(),
                model: MODEL.to_owned(),
                version: VERSION.to_owned(),
            },
        )
        .expect("lane");
    let signal = LimitSignal::new(
        LimitKind::Rate,
        ResetTime::Stated { at_ms: PositiveTimestamp::new(RESET_AT_MS).expect("reset") },
        "vendor_limit".to_owned(),
    )
    .expect("signal");
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(active),
                state(Some((1, API_KEY_GENERATION)), &[0], run),
                Some(context(OBSERVED_AT_MS + 1, Some(signal), Some(MODEL))),
            )
            .expect("requeue")
    );
    store
        .annotate_model_pool_binding(
            run,
            API_KEY_GENERATION,
            account(ACCOUNT_IDS[1]),
            ModelPoolBindingLane {
                lane: ModelLane::ApiKey,
                vendor: "anthropic".to_owned(),
                model: MODEL.to_owned(),
                version: VERSION.to_owned(),
            },
        )
        .expect("api key lane");
    let mut connection = open_in(directory.path());
    let tables: Vec<TextRow> = diesel::sql_query(
        "SELECT name AS text FROM sqlite_schema WHERE type = 'table' AND name GLOB 'model_pool_*' ORDER BY name",
    )
    .load(&mut connection)
    .expect("history tables");
    let expected = [
        ("model_pool_bindings", BINDING_COLUMNS, CREDENTIAL_BINDINGS),
        ("model_pool_capacity_samples", CAPACITY_COLUMNS, SAMPLE_LIMIT as usize),
    ];
    assert_eq!(tables.len(), NEW_TABLES);
    assert_eq!(
        tables.iter().map(|table| table.text.as_str()).collect::<Vec<_>>(),
        expected.iter().map(|(name, _, _)| *name).collect::<Vec<_>>()
    );
    for (table, (_, expected_columns, expected_rows)) in tables.iter().zip(expected) {
        let columns: Vec<TextRow> =
            diesel::sql_query("SELECT name AS text FROM pragma_table_info(?) ORDER BY cid")
                .bind::<Text, _>(&table.text)
                .load(&mut connection)
                .expect("history columns");
        assert_eq!(columns.len(), expected_columns, "{}", table.text);
        for column in columns {
            let query = format!(
                "SELECT CAST({} AS TEXT) AS text FROM {}",
                quoted_identifier(&column.text),
                quoted_identifier(&table.text)
            );
            let values: Vec<NullableTextRow> =
                diesel::sql_query(query).load(&mut connection).expect("history values");
            assert_eq!(values.len(), expected_rows, "{}.{}", table.text, column.text);
            for value in values.into_iter().filter_map(|row| row.text) {
                let lower = value.to_ascii_lowercase();
                for marker in [SECRET, "keychain:", PROFILE_CONTENT, "credential"] {
                    assert!(
                        !lower.contains(marker),
                        "credential marker in {}.{}",
                        table.text,
                        column.text
                    );
                }
            }
        }
    }
}

#[test]
fn capacity_retention_bound_is_enforced_at_write() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let mut previous = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, previous.clone()).expect("initial state"));
    for index in 0..EXPECTED_BINDINGS {
        let next = state(None, &[index], run);
        assert!(
            store
                .compare_model_account_pool_state_observed(
                    Some(previous),
                    next.clone(),
                    Some(context(OBSERVED_AT_MS + index as i64, None, None)),
                )
                .expect("sample")
        );
        previous = next;
    }
    let mut connection = open_in(directory.path());
    let count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("sample count");
    assert_eq!(count.count, i64::from(SAMPLE_LIMIT));
    drop(connection);
    let mut invalid = context(OBSERVED_AT_MS + EXPECTED_BINDINGS as i64, None, None);
    invalid.max_capacity_samples = MAX_POOL_CAPACITY_SAMPLE_LIMIT + 1;
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(previous.clone()),
                previous,
                Some(invalid)
            )
            .is_err()
    );
}

#[test]
fn large_downward_sample_limit_keeps_pool_transition_pruning_bounded() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut settings = configured_settings();
    settings.capacity_sample_limit = MAX_POOL_CAPACITY_SAMPLE_LIMIT;
    store.set_pool_history_retention(settings).expect("large sample limit");
    let mut connection = open_in(directory.path());
    diesel::sql_query(
        "WITH RECURSIVE samples(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM samples WHERE id < ?) INSERT INTO model_pool_capacity_samples (observed_at_ms, eligible_slots, cooling_slots) SELECT id, 1, 0 FROM samples",
    )
    .bind::<BigInt, _>(i64::from(MAX_POOL_CAPACITY_SAMPLE_LIMIT))
    .execute(&mut connection)
    .expect("large sample history");
    let seeded: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("seeded count");
    assert_eq!(seeded.count, i64::from(MAX_POOL_CAPACITY_SAMPLE_LIMIT));
    drop(connection);

    settings.capacity_sample_limit = 1;
    store.set_pool_history_retention(settings).expect("reduced limit");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            CONFIGURED_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("immediate bounded sweep");
    assert!(sweep.has_more);
    let mut connection = open_in(directory.path());
    let before: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("remaining samples");
    assert_eq!(before.count, i64::from(MAX_POOL_CAPACITY_SAMPLE_LIMIT - AGENT_RETENTION_BATCH_MAX));
    drop(connection);

    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let initial = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, initial.clone()).expect("initial pool"));
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(initial),
                state(None, &[0], run),
                Some(context(CONFIGURED_NOW_MS, None, None)),
            )
            .expect("bounded transition")
    );
    let mut connection = open_in(directory.path());
    let after: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("samples after transition");
    assert!(before.count > i64::from(settings.capacity_sample_limit + AGENT_RETENTION_BATCH_MAX));
    assert_eq!(after.count, i64::from(settings.capacity_sample_limit));
}

#[test]
fn pool_transition_trims_expired_samples_in_bounded_batches_without_budget_error() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let seeded_total = SAMPLE_LIMIT
        + EXPIRED_SAMPLE_FULL_BATCHES * AGENT_RETENTION_BATCH_MAX
        + EXPIRED_SAMPLE_REMAINDER;
    let mut connection = open_in(directory.path());
    diesel::sql_query(
        "WITH RECURSIVE samples(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM samples WHERE id < ?) INSERT INTO model_pool_capacity_samples (observed_at_ms, eligible_slots, cooling_slots) SELECT id, 1, 0 FROM samples",
    )
    .bind::<BigInt, _>(i64::from(seeded_total))
    .execute(&mut connection)
    .expect("expired sample history");
    let seeded: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("seeded count");
    assert_eq!(seeded.count, i64::from(seeded_total));
    assert!(seeded.count > i64::from(SAMPLE_LIMIT + AGENT_RETENTION_BATCH_MAX));
    drop(connection);

    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let initial = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, initial.clone()).expect("initial pool"));
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(initial),
                state(None, &[0], run),
                Some(context(OBSERVED_AT_MS, None, None)),
            )
            .expect("transition trims without a budget error")
    );
    let mut connection = open_in(directory.path());
    let after: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("samples after transition");
    assert_eq!(after.count, i64::from(SAMPLE_LIMIT));
}

#[test]
fn run_retention_deletes_unreleased_bindings_in_batches_before_deleting_the_run() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expired = AgentRunId::from_bytes([RUN_SEED; 16]);
    let retained = AgentRunId::from_bytes([RECENT_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    for run in [expired, retained] {
        seed_run(&mut connection, run);
        diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .execute(&mut connection)
            .expect("terminal run");
    }
    diesel::sql_query("UPDATE agent_runs SET updated_at_ms = ? WHERE run_id = ?")
        .bind::<BigInt, _>(OBSERVED_AT_MS + 1)
        .bind::<Text, _>(retained.to_hex())
        .execute(&mut connection)
        .expect("newer terminal run");
    for generation in 1..=RUN_BINDING_HISTORY_COUNT {
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms) VALUES (?, ?, ?, ?)",
        )
        .bind::<Text, _>(expired.to_hex())
        .bind::<BigInt, _>(generation)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .bind::<BigInt, _>(OBSERVED_AT_MS)
        .execute(&mut connection)
        .expect("unreleased binding");
    }
    drop(connection);
    let mut settings = configured_settings();
    settings.terminal_run_age_ms = CONFIGURED_RUN_AGE_MS;
    settings.max_terminal_runs = RUN_LIMIT_BEFORE_DECREASE;
    settings.binding_age_ms = None;
    settings.max_bindings = None;
    store.set_pool_history_retention(settings).expect("original run limit");
    settings.max_terminal_runs = RUN_LIMIT_AFTER_DECREASE;
    store.set_pool_history_retention(settings).expect("lower run limit");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    for (remaining_bindings, remaining_runs, has_more) in
        [(3, 2, true), (1, 2, true), (0, 1, false)]
    {
        let sweep = runtime
            .block_on(store.sweep_configured_agent_retention(
                directory.path(),
                CONFIGURED_NOW_MS,
                RUN_BINDING_BATCH_LIMIT,
            ))
            .expect("bounded run sweep");
        assert_eq!(sweep.has_more, has_more);
        let mut connection = open_in(directory.path());
        let bindings: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
                .bind::<Text, _>(expired.to_hex())
                .get_result(&mut connection)
                .expect("remaining bindings");
        assert_eq!(bindings.count, remaining_bindings);
        let runs: CountRow = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
            .get_result(&mut connection)
            .expect("remaining runs");
        assert_eq!(runs.count, remaining_runs);
        let retained_count: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
                .bind::<Text, _>(retained.to_hex())
                .get_result(&mut connection)
                .expect("retained run");
        assert_eq!(retained_count.count, EXPECTED_SINGLE_ROW_COUNT);
    }
}

#[test]
fn age_only_retention_prunes_terminal_legacy_bindings_regardless_of_age() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expired = AgentRunId::from_bytes([RUN_SEED; 16]);
    let recent = AgentRunId::from_bytes([RECENT_RUN_SEED; 16]);
    let active = AgentRunId::from_bytes([ACTIVE_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    for run in [expired, recent, active] {
        seed_run(&mut connection, run);
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id) VALUES (?, 1, ?)",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .execute(&mut connection)
        .expect("timestamp-less legacy binding");
    }
    for run in [expired, recent] {
        diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .execute(&mut connection)
            .expect("terminal run");
    }
    diesel::sql_query("UPDATE agent_runs SET updated_at_ms = ? WHERE run_id = ?")
        .bind::<BigInt, _>(CONFIGURED_NOW_MS - CONFIGURED_BINDING_AGE_MS + 1)
        .bind::<Text, _>(recent.to_hex())
        .execute(&mut connection)
        .expect("recent terminal run");
    drop(connection);

    let mut settings = configured_settings();
    settings.max_bindings = None;
    store.set_pool_history_retention(settings).expect("age-only retention");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 1))
        .expect("legacy binding sweep");
    assert_eq!(first.removed_runs, 0);
    assert!(first.has_more);
    let second = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 1))
        .expect("remaining legacy binding sweep");
    assert_eq!(second.removed_runs, 0);
    assert!(!second.has_more);
    let mut connection = open_in(directory.path());
    for (run, expected) in [(expired, 0), (recent, 0), (active, 1)] {
        let binding: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
                .bind::<Text, _>(run.to_hex())
                .get_result(&mut connection)
                .expect("remaining binding");
        assert_eq!(binding.count, expected);
    }
    let runs: CountRow = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
        .get_result(&mut connection)
        .expect("retained runs");
    assert_eq!(runs.count, 3);
}

#[test]
fn count_only_retention_prunes_released_active_bindings_but_preserves_live_binding() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let active = AgentRunId::from_bytes([ACTIVE_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_active_binding_history(&mut connection, active);
    drop(connection);
    let mut settings = configured_settings();
    settings.binding_age_ms = None;
    settings.max_bindings = Some(1);
    store.set_pool_history_retention(settings).expect("count-only retention");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 1))
        .expect("active binding sweep");
    assert_eq!(sweep.removed_runs, 0);
    assert!(!sweep.has_more);
    let mut connection = open_in(directory.path());
    assert_recent_and_live_bindings(&mut connection, active);
}

#[test]
fn age_only_retention_prunes_released_active_bindings_but_preserves_live_binding() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let active = AgentRunId::from_bytes([ACTIVE_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_active_binding_history(&mut connection, active);
    drop(connection);
    let mut settings = configured_settings();
    settings.max_bindings = None;
    store.set_pool_history_retention(settings).expect("age-only retention");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 1))
        .expect("active binding sweep");
    assert_eq!(sweep.removed_runs, 0);
    assert!(!sweep.has_more);
    let mut connection = open_in(directory.path());
    assert_recent_and_live_bindings(&mut connection, active);
}

#[test]
fn age_only_retention_prunes_released_bindings_without_runs_in_batches() {
    let mut settings = configured_settings();
    settings.max_bindings = None;
    assert_missing_run_bindings_pruned_in_batches(settings);
}

#[test]
fn count_only_retention_prunes_released_bindings_without_runs_in_batches() {
    let mut settings = configured_settings();
    settings.binding_age_ms = None;
    settings.max_bindings = Some(MISSING_RUN_RETAINED_COUNT);
    assert_missing_run_bindings_pruned_in_batches(settings);
}

#[test]
fn count_only_retention_prunes_stale_terminal_legacy_bindings_in_bounded_batches() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let oldest = AgentRunId::from_bytes([RUN_SEED; 16]);
    let middle = AgentRunId::from_bytes([RECENT_RUN_SEED; 16]);
    let newest = AgentRunId::from_bytes([COUNT_RUN_SEED; 16]);
    let active = AgentRunId::from_bytes([ACTIVE_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    for (run, updated_at_ms) in
        [(oldest, OBSERVED_AT_MS), (middle, OBSERVED_AT_MS + 1), (newest, OBSERVED_AT_MS + 2)]
    {
        seed_run(&mut connection, run);
        diesel::sql_query(
            "UPDATE agent_runs SET state = 'completed', updated_at_ms = ? WHERE run_id = ?",
        )
        .bind::<BigInt, _>(updated_at_ms)
        .bind::<Text, _>(run.to_hex())
        .execute(&mut connection)
        .expect("terminal run");
    }
    seed_run(&mut connection, active);
    for run in [oldest, middle, newest, active] {
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id) VALUES (?, ?, ?)",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<BigInt, _>(LEASE_GENERATION)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .execute(&mut connection)
        .expect("legacy binding");
    }
    drop(connection);
    let mut settings = configured_settings();
    settings.binding_age_ms = None;
    settings.max_bindings = Some(1);
    store.set_pool_history_retention(settings).expect("count-only retention");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    for (remaining_terminal_bindings, has_more) in [(2, true), (1, true), (0, false)] {
        let sweep = runtime
            .block_on(store.sweep_configured_agent_retention(
                directory.path(),
                CONFIGURED_NOW_MS,
                1,
            ))
            .expect("bounded binding sweep");
        assert_eq!(sweep.removed_runs, 0);
        assert_eq!(sweep.has_more, has_more);
        let mut connection = open_in(directory.path());
        let terminal_bindings: CountRow = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM model_pool_bindings b JOIN agent_runs r ON r.run_id = b.run_id WHERE r.state = 'completed'",
        )
        .get_result(&mut connection)
        .expect("terminal binding count");
        assert_eq!(terminal_bindings.count, remaining_terminal_bindings);
        let active_bindings: CountRow = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND released_at_ms IS NULL",
        )
        .bind::<Text, _>(active.to_hex())
        .get_result(&mut connection)
        .expect("live binding count");
        assert_eq!(active_bindings.count, EXPECTED_SINGLE_ROW_COUNT);
    }
    let mut connection = open_in(directory.path());
    for (run, expected) in [(oldest, 0), (middle, 0), (newest, 0)] {
        let remaining: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
                .bind::<Text, _>(run.to_hex())
                .get_result(&mut connection)
                .expect("remaining terminal binding");
        assert_eq!(remaining.count, expected);
    }
}

#[test]
fn terminal_unreleased_binding_is_pruned_within_count_bound_but_live_binding_is_retained() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let active = AgentRunId::from_bytes([ACTIVE_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    seed_run(&mut connection, active);
    diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
        .bind::<Text, _>(run.to_hex())
        .execute(&mut connection)
        .expect("terminal run");
    for bound_run in [run, active] {
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms) VALUES (?, ?, ?, ?)",
        )
        .bind::<Text, _>(bound_run.to_hex())
        .bind::<BigInt, _>(LEASE_GENERATION)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .bind::<BigInt, _>(OBSERVED_AT_MS)
        .execute(&mut connection)
        .expect("unreleased binding");
    }
    drop(connection);
    let mut settings = configured_settings();
    settings.binding_age_ms = None;
    settings.max_bindings = Some(1);
    store.set_pool_history_retention(settings).expect("retention policy");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 1))
        .expect("binding sweep");
    assert!(!sweep.has_more);
    let mut connection = open_in(directory.path());
    for (bound_run, expected) in [(run, 0), (active, EXPECTED_SINGLE_ROW_COUNT)] {
        let remaining: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
                .bind::<Text, _>(bound_run.to_hex())
                .get_result(&mut connection)
                .expect("remaining bindings");
        assert_eq!(remaining.count, expected);
    }
}

#[test]
fn default_retention_prunes_terminal_unreleased_binding_before_run_expires() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
        .bind::<Text, _>(run.to_hex())
        .execute(&mut connection)
        .expect("terminal run");
    diesel::sql_query(
        "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms) VALUES (?, ?, ?, ?)",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(LEASE_GENERATION)
    .bind::<Text, _>(ACCOUNT_IDS[0])
    .bind::<BigInt, _>(OBSERVED_AT_MS)
    .execute(&mut connection)
    .expect("unreleased binding");
    drop(connection);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), OBSERVED_AT_MS, 1))
        .expect("default binding sweep");
    assert_eq!(sweep.removed_runs, 0);
    assert!(!sweep.has_more);
    let mut connection = open_in(directory.path());
    let bindings: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("remaining bindings");
    assert_eq!(bindings.count, 0);
    let runs: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("retained run");
    assert_eq!(runs.count, EXPECTED_SINGLE_ROW_COUNT);
}

#[test]
fn default_run_retention_prunes_terminal_run_with_unreleased_binding() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
        .bind::<Text, _>(run.to_hex())
        .execute(&mut connection)
        .expect("terminal run");
    diesel::sql_query(
        "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms) VALUES (?, ?, ?, ?)",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(LEASE_GENERATION)
    .bind::<Text, _>(ACCOUNT_IDS[0])
    .bind::<BigInt, _>(OBSERVED_AT_MS)
    .execute(&mut connection)
    .expect("unreleased binding");
    drop(connection);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let sweep = runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            OBSERVED_AT_MS + DEFAULT_POOL_HISTORY_RETENTION.terminal_run_age_ms + 1,
            1,
        ))
        .expect("default retention sweep");
    assert_eq!(sweep.removed_runs, 1);
    let mut connection = open_in(directory.path());
    let remaining_runs: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("remaining run");
    assert_eq!(remaining_runs.count, 0);
    let remaining_bindings: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("remaining binding");
    assert_eq!(remaining_bindings.count, 0);
}

#[test]
fn sqlite_json_lease_generation_equality_controls_retention() {
    let generations = [
        ("1", true),
        ("1.0", true),
        ("true", true),
        ("\"1\"", true),
        ("\"1.0\"", true),
        ("\"01\"", true),
        ("\"1x\"", false),
        ("false", false),
        ("null", false),
    ];
    for (generation, retained) in generations {
        let directory = scratch();
        let store = open_app_sql_store(directory.path()).expect("store");
        let run = AgentRunId::from_bytes([RUN_SEED; 16]);
        let mut connection = open_in(directory.path());
        seed_run(&mut connection, run);
        diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .execute(&mut connection)
            .expect("terminal run");
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms) VALUES (?, ?, ?, ?)",
        )
        .bind::<Text, _>(run.to_hex())
        .bind::<BigInt, _>(LEASE_GENERATION)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .bind::<BigInt, _>(OBSERVED_AT_MS)
        .execute(&mut connection)
        .expect("binding");
        let pool_state = format!(
            r#"{{"accounts":[],"leases":{{"{}":{{"generation":{generation}}}}}}}"#,
            run.to_hex()
        );
        diesel::sql_query(
            "INSERT INTO model_account_pool_state (record_key, state_json) VALUES (1, ?)",
        )
        .bind::<Text, _>(pool_state)
        .execute(&mut connection)
        .expect("generation lease");
        drop(connection);

        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let sweep = runtime
            .block_on(store.sweep_configured_agent_retention(
                directory.path(),
                OBSERVED_AT_MS + DEFAULT_POOL_HISTORY_RETENTION.terminal_run_age_ms + 1,
                1,
            ))
            .expect("retention sweep");
        assert_eq!(sweep.removed_runs, 0);
        let mut connection = open_in(directory.path());
        let run_count: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
                .bind::<Text, _>(run.to_hex())
                .get_result(&mut connection)
                .expect("remaining run");
        assert_eq!(run_count.count, EXPECTED_SINGLE_ROW_COUNT);
        let binding: CountRow =
            diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
                .bind::<Text, _>(run.to_hex())
                .get_result(&mut connection)
                .expect("remaining binding");
        assert_eq!(binding.count, i64::from(retained));
    }
}

fn assert_terminal_sweep_waits_for_pool_settlement(
    now_ms: i64,
    expected_run_count: i64,
    expected_binding_count: i64,
) {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    drop(connection);
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(AccountProfile {
                id: account(ACCOUNT_IDS[0]),
                tool: AccountToolKind::ClaudeCode,
                label: "pool account".to_owned(),
                credential: AccountCredentialReference::SubscriptionProfile,
                enabled: true,
                concurrency_cap: 1,
                created_at_unix_seconds: 1,
                updated_at_unix_seconds: 1,
            }),
        )
        .expect("registered account");
    let idle = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, idle.clone()).expect("idle pool"));
    let leased = state(Some((0, LEASE_GENERATION as u64)), &[], run);
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(idle),
                leased.clone(),
                Some(context(OBSERVED_AT_MS, None, Some(MODEL))),
            )
            .expect("held pool lease")
    );
    let mut connection = open_in(directory.path());
    diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
        .bind::<Text, _>(run.to_hex())
        .execute(&mut connection)
        .expect("terminal run before pool settlement");
    drop(connection);

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), now_ms, 1))
        .expect("sweep between terminal state and lease settlement");
    assert_eq!(first.removed_runs, 0);
    let mut connection = open_in(directory.path());
    let binding: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND generation = ? AND released_at_ms IS NULL",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(LEASE_GENERATION)
    .get_result(&mut connection)
    .expect("held binding after sweep");
    assert_eq!(binding.count, EXPECTED_SINGLE_ROW_COUNT);
    let retained_run: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("run retained until settlement");
    assert_eq!(retained_run.count, EXPECTED_SINGLE_ROW_COUNT);
    drop(connection);

    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(leased),
                state(None, &[], run),
                Some(context(now_ms + 1, None, None)),
            )
            .expect("settle held pool lease")
    );
    let mut connection = open_in(directory.path());
    let settled: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND generation = ? AND released_at_ms = ?",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(LEASE_GENERATION)
    .bind::<BigInt, _>(now_ms + 1)
    .get_result(&mut connection)
    .expect("settled binding");
    assert_eq!(settled.count, EXPECTED_SINGLE_ROW_COUNT);
    let held: CountRow = diesel::sql_query(
        "SELECT json_extract(state_json, '$.accounts[0].held') AS count FROM model_account_pool_state",
    )
    .get_result(&mut connection)
    .expect("released pool slot");
    assert_eq!(held.count, 0);
    drop(connection);

    runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), now_ms + 2, 1))
        .expect("sweep after pool settlement");
    let mut connection = open_in(directory.path());
    let bindings: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("binding pruned after settlement");
    assert_eq!(bindings.count, expected_binding_count);
    let runs: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("run retained according to age");
    assert_eq!(runs.count, expected_run_count);
}

#[test]
fn terminal_binding_sweep_preserves_held_lease_until_settlement() {
    assert_terminal_sweep_waits_for_pool_settlement(
        OBSERVED_AT_MS,
        EXPECTED_SINGLE_ROW_COUNT,
        EXPECTED_SINGLE_ROW_COUNT,
    );
}

#[test]
fn terminal_run_sweep_preserves_held_lease_until_settlement() {
    assert_terminal_sweep_waits_for_pool_settlement(
        OBSERVED_AT_MS + DEFAULT_POOL_HISTORY_RETENTION.terminal_run_age_ms + 1,
        0,
        0,
    );
}

#[test]
fn missing_run_binding_survives_startup_sweep_until_pool_lease_is_released() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([MISSING_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, run);
    drop(connection);
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(AccountProfile {
                id: account(ACCOUNT_IDS[0]),
                tool: AccountToolKind::ClaudeCode,
                label: "pool account".to_owned(),
                credential: AccountCredentialReference::SubscriptionProfile,
                enabled: true,
                concurrency_cap: 1,
                created_at_unix_seconds: 1,
                updated_at_unix_seconds: 1,
            }),
        )
        .expect("registered account");
    store.set_pool_history_retention(configured_settings()).expect("retention settings");
    let idle = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, idle.clone()).expect("idle pool"));
    let leased = state(Some((0, LEASE_GENERATION as u64)), &[], run);
    assert!(
        store
            .compare_model_account_pool_state_observed(
                Some(idle),
                leased.clone(),
                Some(context(OBSERVED_AT_MS, None, Some(MODEL))),
            )
            .expect("held pool lease")
    );
    let mut connection = open_in(directory.path());
    diesel::sql_query("DELETE FROM agent_runs WHERE run_id = ?")
        .bind::<Text, _>(run.to_hex())
        .execute(&mut connection)
        .expect("remove run before reconciliation");
    let missing: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("missing run");
    assert_eq!(missing.count, 0);
    drop(connection);
    close_owner(&store);

    let reopened = open_app_sql_store(directory.path()).expect("reopened store");
    assert_eq!(
        reopened.load_model_account_pool_state().expect("persisted pool state"),
        Some(leased.clone())
    );
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime
        .block_on(reopened.sweep_configured_agent_retention(
            directory.path(),
            CONFIGURED_NOW_MS,
            MISSING_RUN_BATCH_LIMIT,
        ))
        .expect("startup sweep before reconciliation");
    assert_eq!(first.removed_runs, 0);
    assert!(!first.has_more);
    let mut connection = open_in(directory.path());
    let held_binding: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND generation = ? AND released_at_ms IS NULL",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(LEASE_GENERATION)
    .get_result(&mut connection)
    .expect("binding retained during lease");
    assert_eq!(held_binding.count, EXPECTED_SINGLE_ROW_COUNT);
    drop(connection);

    assert!(
        reopened
            .compare_model_account_pool_state_observed(
                Some(leased),
                state(None, &[], run),
                Some(context(MISSING_RUN_RELEASED_AT_MS, None, None)),
            )
            .expect("reconcile held lease")
    );
    let mut connection = open_in(directory.path());
    let released: CountRow = diesel::sql_query(
        "SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ? AND generation = ? AND released_at_ms = ?",
    )
    .bind::<Text, _>(run.to_hex())
    .bind::<BigInt, _>(LEASE_GENERATION)
    .bind::<BigInt, _>(MISSING_RUN_RELEASED_AT_MS)
    .get_result(&mut connection)
    .expect("released binding");
    assert_eq!(released.count, EXPECTED_SINGLE_ROW_COUNT);
    let held: CountRow = diesel::sql_query(
        "SELECT json_extract(state_json, '$.accounts[0].held') AS count FROM model_account_pool_state",
    )
    .get_result(&mut connection)
    .expect("released pool slot");
    assert_eq!(held.count, 0);
    drop(connection);

    let second = runtime
        .block_on(reopened.sweep_configured_agent_retention(
            directory.path(),
            MISSING_RUN_PRUNE_AT_MS,
            MISSING_RUN_BATCH_LIMIT,
        ))
        .expect("sweep after reconciliation");
    assert_eq!(second.removed_runs, 0);
    assert!(!second.has_more);
    let mut connection = open_in(directory.path());
    let remaining: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(run.to_hex())
            .get_result(&mut connection)
            .expect("pruned binding");
    assert_eq!(remaining.count, 0);
}

#[test]
fn configured_pool_history_bound_prunes_bindings_and_samples() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let terminal = AgentRunId::from_bytes([RUN_SEED; 16]);
    let active = AgentRunId::from_bytes([ACTIVE_RUN_SEED; 16]);
    let mut connection = open_in(directory.path());
    seed_run(&mut connection, terminal);
    seed_run(&mut connection, active);
    diesel::sql_query("UPDATE agent_runs SET state = 'completed' WHERE run_id = ?")
        .bind::<Text, _>(terminal.to_hex())
        .execute(&mut connection)
        .expect("terminal state");
    for (index, released_at_ms) in BINDING_TIMES.into_iter().enumerate() {
        diesel::sql_query("INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms) VALUES (?, ?, ?, ?, ?)")
            .bind::<Text, _>(terminal.to_hex())
            .bind::<BigInt, _>((index + 1) as i64)
            .bind::<Text, _>(ACCOUNT_IDS[0])
            .bind::<BigInt, _>(released_at_ms - 1)
            .bind::<BigInt, _>(released_at_ms)
            .execute(&mut connection)
            .expect("terminal binding");
    }
    diesel::sql_query("INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms) VALUES (?, ?, ?, ?, ?)")
        .bind::<Text, _>(active.to_hex())
        .bind::<BigInt, _>(1)
        .bind::<Text, _>(ACCOUNT_IDS[0])
        .bind::<BigInt, _>(BINDING_TIMES[0] - 1)
        .bind::<BigInt, _>(BINDING_TIMES[0])
        .execute(&mut connection)
        .expect("active binding");
    drop(connection);
    let mut settings = configured_settings();
    settings.binding_age_ms = None;
    settings.capacity_sample_limit = BINDING_TIMES.len() as u32;
    store.set_pool_history_retention(settings).expect("configured settings");
    let mut previous = state(None, &[], terminal);
    assert!(store.compare_model_account_pool_state(None, previous.clone()).expect("initial pool"));
    for index in 0..EXPECTED_BINDINGS {
        let next = state(None, &[index], terminal);
        assert!(
            store
                .compare_model_account_pool_state_observed(
                    Some(previous),
                    next.clone(),
                    Some(context(OBSERVED_AT_MS + index as i64, None, None)),
                )
                .expect("sample")
        );
        previous = next;
    }
    settings.capacity_sample_limit = CONFIGURED_SAMPLE_COUNT;
    store.set_pool_history_retention(settings).expect("reduced sample setting");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 2))
        .expect("count sweep");
    assert_eq!(first.removed_runs, 0);
    let mut connection = open_in(directory.path());
    let terminal_count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(terminal.to_hex())
            .get_result(&mut connection)
            .expect("terminal binding count");
    assert_eq!(terminal_count.count, BINDING_TIMES.len() as i64 - 1);
    let sample_count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("sample count");
    assert_eq!(sample_count.count, i64::from(CONFIGURED_SAMPLE_COUNT));
    let active_count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(active.to_hex())
            .get_result(&mut connection)
            .expect("active binding count");
    assert_eq!(active_count.count, 0);
    drop(connection);
    settings.binding_age_ms = Some(CONFIGURED_BINDING_AGE_MS);
    store.set_pool_history_retention(settings).expect("age setting");
    runtime
        .block_on(store.sweep_configured_agent_retention(directory.path(), CONFIGURED_NOW_MS, 2))
        .expect("age sweep");
    let mut connection = open_in(directory.path());
    let terminal_count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(terminal.to_hex())
            .get_result(&mut connection)
            .expect("age retained binding");
    assert_eq!(terminal_count.count, 1);
    let active_count: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(active.to_hex())
            .get_result(&mut connection)
            .expect("active binding");
    assert_eq!(active_count.count, 0);
    let run_count: CountRow = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
        .get_result(&mut connection)
        .expect("run history");
    assert_eq!(run_count.count, 2);
    drop(connection);
    let active_history = runtime
        .block_on(store.get_model_pool_observability(active, CONFIGURED_NOW_MS))
        .expect("active history");
    let ModelPoolObservability::Available { bindings, .. } = active_history else {
        panic!("active history unavailable");
    };
    assert!(bindings.is_empty());
}

#[test]
fn invalid_pool_history_retention_preserves_previous_policy() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    assert_eq!(
        store.load_pool_history_retention().expect("default"),
        DEFAULT_POOL_HISTORY_RETENTION
    );
    let previous = configured_settings();
    store.set_pool_history_retention(previous).expect("initial setting");
    let invalid = [
        PoolHistoryRetentionSettings { terminal_run_age_ms: 0, ..previous },
        PoolHistoryRetentionSettings { terminal_run_age_ms: MAX_HISTORY_AGE_MS + 1, ..previous },
        PoolHistoryRetentionSettings { max_terminal_runs: 0, ..previous },
        PoolHistoryRetentionSettings { max_terminal_runs: MAX_TERMINAL_RUNS + 1, ..previous },
        PoolHistoryRetentionSettings { binding_age_ms: Some(0), ..previous },
        PoolHistoryRetentionSettings { binding_age_ms: Some(MAX_HISTORY_AGE_MS + 1), ..previous },
        PoolHistoryRetentionSettings { max_bindings: Some(0), ..previous },
        PoolHistoryRetentionSettings { max_bindings: Some(MAX_POOL_BINDINGS + 1), ..previous },
        PoolHistoryRetentionSettings { capacity_sample_limit: 0, ..previous },
        PoolHistoryRetentionSettings {
            capacity_sample_limit: MAX_POOL_CAPACITY_SAMPLE_LIMIT + 1,
            ..previous
        },
    ];
    assert_eq!(invalid.len(), INVALID_RETENTION_CASE_COUNT);
    for proposed in invalid {
        assert!(matches!(
            store.set_pool_history_retention(proposed),
            Err(shared_errors::Error::AgentHistory {
                reason: shared_errors::AgentHistoryRejection::InvalidRetentionSettings,
            })
        ));
        assert_eq!(store.load_pool_history_retention().expect("unchanged"), previous);
    }
    assert_eq!(store.load_pool_history_retention().expect("active setting"), previous);
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let mut state_before = state(None, &[], run);
    assert!(store.compare_model_account_pool_state(None, state_before.clone()).expect("pool"));
    for index in 0..EXPECTED_BINDINGS {
        let state_after = state(None, &[index], run);
        let mut observation = context(OBSERVED_AT_MS + index as i64, None, None);
        observation.max_capacity_samples = BINDING_TIMES.len() as u32;
        assert!(
            store
                .compare_model_account_pool_state_observed(
                    Some(state_before),
                    state_after.clone(),
                    Some(observation),
                )
                .expect("active sample bound")
        );
        state_before = state_after;
    }
    let mut connection = open_in(directory.path());
    let retained: CountRow =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("active samples");
    assert_eq!(retained.count, i64::from(previous.capacity_sample_limit));
    drop(connection);
    close_owner(&store);
    let reopened = open_app_sql_store(directory.path()).expect("reopened");
    assert_eq!(reopened.load_pool_history_retention().expect("persisted setting"), previous);
}

#[test]
fn absent_run_returns_typed_unavailable_state() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let run = AgentRunId::from_bytes([RUN_SEED; 16]);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let view = runtime
        .block_on(store.get_model_pool_observability(run, OBSERVED_AT_MS))
        .expect("typed read");
    assert_eq!(view, ModelPoolObservability::Unavailable);
}
