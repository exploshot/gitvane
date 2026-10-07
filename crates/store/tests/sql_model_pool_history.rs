use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel_migrations::MigrationHarness;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_history::AgentRetentionPolicy;
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    LimitKind, LimitSignal, ModelLane, PositiveTimestamp, ResetTime,
};
use shared_types::model_pool_history::{ModelPoolLimitOutcome, ModelPoolObservability};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use store::{
    AccountRegistryMutation, MAX_POOL_CAPACITY_SAMPLE_LIMIT, MIGRATIONS, ModelPoolBindingLane,
    PoolTransitionContext, open_app_sql_store,
};

use crate::sql_support::{open_in, revert_after, scratch, user_table_names};

const ACCOUNT_IDS: [&str; 3] = [
    "00000000-0000-0000-0000-000000000001",
    "00000000-0000-0000-0000-000000000002",
    "00000000-0000-0000-0000-000000000003",
];
const RUN_SEED: u8 = 61;
const OBSERVED_AT_MS: i64 = 10_000;
const RESET_AT_MS: i64 = 20_000;
const SAMPLE_LIMIT: u32 = 2;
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

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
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
    drop(store);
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
    drop(store);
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
        .expect("add subscription account");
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
