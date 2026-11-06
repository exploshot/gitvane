use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_types::agent_history::AgentRetentionPolicy;
use shared_types::agent_history::PoolHistoryRetentionSettings;
use shared_types::agent_runtime::AgentRunId;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use store::{AGENT_RETENTION_BATCH_MAX, MAX_HISTORY_AGE_MS, SqlStore, open_app_sql_store};

use crate::sql_support::{open_in, scratch};

const TERMINAL_RUN_SEEDS: [u8; 3] = [81, 82, 83];
const BINDINGS_PER_RUN: i64 = 50_000;
const SEEDED_BINDINGS: i64 = BINDINGS_PER_RUN * TERMINAL_RUN_SEEDS.len() as i64;
const RETAINED_BINDINGS: u32 = 100_000;
const EXPECTED_OVERFLOW: i64 = SEEDED_BINDINGS - RETAINED_BINDINGS as i64;
const RUN_UPDATED_AT_MS: i64 = 10_000;
const FIRST_RELEASE_MS: i64 = 20_000;
const RELEASE_STEP_MS: i64 = 3;
const SWEEP_NOW_MS: i64 = 100_000_000;
const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000001";
const TAKEN_AT_MS: i64 = 1;
const CONCURRENT_READS: u32 = 20;
const SWEEP_BATCHES: i64 = 3;
const KEYSET_SEEDED_RUNS: i64 = 130;
const KEYSET_BLOCKED_RUNS: i64 = 50;
const KEYSET_RUN_AGE_MS: i64 = 1_000_000;
const KEYSET_MAX_TERMINAL_RUNS: u32 = 1_000;
const MICROVM_DIGEST_LENGTH: usize = 64;
const ORPHAN_BINDINGS: i64 = AGENT_RETENTION_BATCH_MAX as i64 + 20;

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn settings() -> PoolHistoryRetentionSettings {
    PoolHistoryRetentionSettings {
        terminal_run_age_ms: MAX_HISTORY_AGE_MS,
        max_terminal_runs: TERMINAL_RUN_SEEDS.len() as u32 + 1,
        binding_age_ms: Some(MAX_HISTORY_AGE_MS),
        max_bindings: Some(RETAINED_BINDINGS),
        capacity_sample_limit: 1,
    }
}

fn seed_released_bindings(directory: &std::path::Path) {
    let mut connection = open_in(directory);
    for (index, seed) in TERMINAL_RUN_SEEDS.iter().enumerate() {
        let run = AgentRunId::from_bytes([*seed; 16]).to_hex();
        diesel::sql_query(
            "INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, 'group', 'repository', 'local_task', 'task', 'completed', 'direct_process', 0, 0, 'none', ?, ?)",
        )
        .bind::<Text, _>(&run)
        .bind::<BigInt, _>(RUN_UPDATED_AT_MS)
        .bind::<BigInt, _>(RUN_UPDATED_AT_MS)
        .execute(&mut connection)
        .expect("terminal run");
        diesel::sql_query(
            "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms, released_at_ms) WITH RECURSIVE sequence(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM sequence WHERE n < ?) SELECT ?, n, ?, ?, ? + n * ? + ? FROM sequence",
        )
        .bind::<BigInt, _>(BINDINGS_PER_RUN)
        .bind::<Text, _>(&run)
        .bind::<Text, _>(ACCOUNT_ID)
        .bind::<BigInt, _>(TAKEN_AT_MS)
        .bind::<BigInt, _>(FIRST_RELEASE_MS)
        .bind::<BigInt, _>(RELEASE_STEP_MS * TERMINAL_RUN_SEEDS.len() as i64)
        .bind::<BigInt, _>(RELEASE_STEP_MS * index as i64)
        .execute(&mut connection)
        .expect("released bindings");
    }
}

fn binding_count(directory: &std::path::Path) -> i64 {
    let mut connection = open_in(directory);
    diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings")
        .get_result::<CountRow>(&mut connection)
        .expect("binding count")
        .count
}

fn run_count(directory: &std::path::Path) -> i64 {
    let mut connection = open_in(directory);
    diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs")
        .get_result::<CountRow>(&mut connection)
        .expect("run count")
        .count
}

fn seeded_store(directory: &std::path::Path) -> SqlStore {
    seed_released_bindings(directory);
    assert_eq!(binding_count(directory), SEEDED_BINDINGS);
    assert_eq!(run_count(directory), TERMINAL_RUN_SEEDS.len() as i64);
    let store = open_app_sql_store(directory).expect("store");
    store.set_pool_history_retention(settings()).expect("retention settings");
    store
}

#[test]
fn one_sweep_batch_over_a_150000_binding_history_removes_at_most_one_batch() {
    let directory = scratch();
    let store = seeded_store(directory.path());
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut remaining = SEEDED_BINDINGS;
    for batch in 1..=SWEEP_BATCHES {
        let sweep = runtime
            .block_on(store.sweep_configured_agent_retention(
                directory.path(),
                SWEEP_NOW_MS,
                AGENT_RETENTION_BATCH_MAX,
            ))
            .expect("sweep batch");
        let after = binding_count(directory.path());
        let removed = remaining - after;
        assert!(removed > 0, "batch {batch} removed nothing");
        assert!(removed <= i64::from(AGENT_RETENTION_BATCH_MAX), "batch {batch} removed {removed}");
        assert_eq!(sweep.removed_runs, 0);
        assert!(sweep.has_more);
        remaining = after;
    }
    assert_eq!(remaining, SEEDED_BINDINGS - SWEEP_BATCHES * i64::from(AGENT_RETENTION_BATCH_MAX));
    assert_eq!(
        remaining - i64::from(RETAINED_BINDINGS),
        EXPECTED_OVERFLOW - SWEEP_BATCHES * i64::from(AGENT_RETENTION_BATCH_MAX)
    );
    assert!(remaining > i64::from(RETAINED_BINDINGS));
    assert_eq!(run_count(directory.path()), TERMINAL_RUN_SEEDS.len() as i64);
}

#[test]
fn the_oldest_released_bindings_are_the_ones_removed() {
    let directory = scratch();
    let store = seeded_store(directory.path());
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            SWEEP_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("sweep batch");
    let removed = i64::from(AGENT_RETENTION_BATCH_MAX);
    let runs = TERMINAL_RUN_SEEDS.len() as i64;
    let first_survivor_n = removed / runs + 1;
    let first_survivor_index = removed % runs;
    let expected_oldest = FIRST_RELEASE_MS
        + first_survivor_n * RELEASE_STEP_MS * runs
        + first_survivor_index * RELEASE_STEP_MS;
    let mut connection = open_in(directory.path());
    let oldest_survivor =
        diesel::sql_query("SELECT MIN(released_at_ms) AS count FROM model_pool_bindings")
            .get_result::<CountRow>(&mut connection)
            .expect("oldest survivor")
            .count;
    assert_eq!(oldest_survivor, expected_oldest);
    let survivors = binding_count(directory.path());
    assert_eq!(survivors, SEEDED_BINDINGS - removed);
}

#[test]
fn an_unrelated_store_read_completes_while_sweeps_loop() {
    let directory = scratch();
    let store = Arc::new(seeded_store(directory.path()));
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let stop = Arc::new(AtomicBool::new(false));
    let sweeps = Arc::new(AtomicU32::new(0));
    let path = directory.path().to_path_buf();
    let sweeper = {
        let store = Arc::clone(&store);
        let stop = Arc::clone(&stop);
        let sweeps = Arc::clone(&sweeps);
        runtime.spawn(async move {
            while !stop.load(Ordering::SeqCst) {
                store
                    .sweep_configured_agent_retention(
                        &path,
                        SWEEP_NOW_MS,
                        AGENT_RETENTION_BATCH_MAX,
                    )
                    .await
                    .expect("looping sweep");
                sweeps.fetch_add(1, Ordering::SeqCst);
            }
        })
    };
    let mut reads = 0_u32;
    runtime.block_on(async {
        for _ in 0..CONCURRENT_READS {
            store.unread_agent_run_output_count().await.expect("unrelated read");
            reads += 1;
        }
    });
    stop.store(true, Ordering::SeqCst);
    runtime.block_on(sweeper).expect("sweeper task");
    assert_eq!(reads, CONCURRENT_READS);
    assert!(sweeps.load(Ordering::SeqCst) >= 1, "no sweep ran during the reads");
}

fn seed_runs_with_blocked_sessions(directory: &std::path::Path) {
    let mut connection = open_in(directory);
    diesel::sql_query(
        "INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) WITH RECURSIVE sequence(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM sequence WHERE n < ?) SELECT printf('%032x', n), 'group', 'repository', 'local_task', 'task', 'completed', 'direct_process', 0, 0, 'none', n, n FROM sequence",
    )
    .bind::<BigInt, _>(KEYSET_SEEDED_RUNS)
    .execute(&mut connection)
    .expect("terminal runs");
    diesel::sql_query(
        "INSERT INTO microvm_sessions (session_id, run_id, run_fence, architecture, isolation_class, state, guest_digest, process_identity, scratch_path, worktree_identity, created_at_ms, updated_at_ms) WITH RECURSIVE sequence(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM sequence WHERE n < ?) SELECT 'session-' || n, printf('%032x', n), 0, 'aarch64', 'microVm', 'ready', ?, 'process', '/tmp/scratch', 'worktree', n, n FROM sequence",
    )
    .bind::<BigInt, _>(KEYSET_BLOCKED_RUNS)
    .bind::<Text, _>("a".repeat(MICROVM_DIGEST_LENGTH))
    .execute(&mut connection)
    .expect("blocking sessions");
}

#[test]
fn run_candidates_skip_blocked_runs_across_keyset_pages() {
    let directory = scratch();
    seed_runs_with_blocked_sessions(directory.path());
    assert_eq!(run_count(directory.path()), KEYSET_SEEDED_RUNS);
    let store = open_app_sql_store(directory.path()).expect("store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let policy = AgentRetentionPolicy {
        terminal_run_age_ms: KEYSET_RUN_AGE_MS,
        max_terminal_runs: KEYSET_MAX_TERMINAL_RUNS,
    };
    let page_size = i64::from(AGENT_RETENTION_BATCH_MAX) + 1;
    assert!(KEYSET_BLOCKED_RUNS < page_size);
    assert!(KEYSET_SEEDED_RUNS > page_size);
    let sweep = runtime
        .block_on(store.sweep_agent_retention(
            directory.path(),
            policy,
            SWEEP_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("sweep");
    let unblocked = KEYSET_SEEDED_RUNS - KEYSET_BLOCKED_RUNS;
    assert!(unblocked <= i64::from(AGENT_RETENTION_BATCH_MAX));
    assert_eq!(i64::from(sweep.removed_runs), unblocked);
    assert_eq!(run_count(directory.path()), KEYSET_BLOCKED_RUNS);
    let mut connection = open_in(directory.path());
    let survivors_outside_blocked_set =
        diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE updated_at_ms > ?")
            .bind::<BigInt, _>(KEYSET_BLOCKED_RUNS)
            .get_result::<CountRow>(&mut connection)
            .expect("survivors outside blocked set")
            .count;
    assert_eq!(survivors_outside_blocked_set, 0);
}

#[test]
fn unreleased_bindings_of_missing_runs_are_removed_one_batch_at_a_time() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    diesel::sql_query(
        "INSERT INTO model_pool_bindings (run_id, generation, account_id, taken_at_ms) WITH RECURSIVE sequence(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM sequence WHERE n < ?) SELECT printf('%032x', n), 1, ?, ? FROM sequence",
    )
    .bind::<BigInt, _>(ORPHAN_BINDINGS)
    .bind::<Text, _>(ACCOUNT_ID)
    .bind::<BigInt, _>(TAKEN_AT_MS)
    .execute(&mut connection)
    .expect("orphan bindings");
    drop(connection);
    assert_eq!(binding_count(directory.path()), ORPHAN_BINDINGS);
    let store = open_app_sql_store(directory.path()).expect("store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            SWEEP_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("first sweep");
    assert!(first.has_more);
    assert_eq!(
        binding_count(directory.path()),
        ORPHAN_BINDINGS - i64::from(AGENT_RETENTION_BATCH_MAX)
    );
    runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            SWEEP_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("second sweep");
    assert_eq!(binding_count(directory.path()), 0);
}
