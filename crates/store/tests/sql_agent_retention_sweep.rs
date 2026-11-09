use shared_types::agent_history::AgentRetentionPolicy;
use shared_types::agent_history::PoolHistoryRetentionSettings;
use shared_types::agent_runtime::AgentRunId;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use store::{
    AGENT_RETENTION_BATCH_MAX, BusFixture, MAX_HISTORY_AGE_MS, SqlStore, StoredAgentRun,
    StoredMicroVmSession, StoredModelPoolBinding, open_app_sql_store,
};

use crate::sql_support::scratch;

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
const ORPHAN_GENERATION: i64 = 1;
const RUN_OWNER: &str = "owner";
const COMPLETED_STATE: &str = "completed";
const DIRECT_PROCESS_ISOLATION: &str = "direct_process";
const NO_DISPOSITION: &str = "none";
const SESSION_ARCHITECTURE: &str = "aarch64";
const SESSION_ISOLATION: &str = "microVm";
const READY_SESSION_STATE: &str = "ready";
const SESSION_PROCESS: &str = "process";
const SESSION_SCRATCH: &str = "scratch";
const SESSION_WORKTREE: &str = "worktree";

fn settings() -> PoolHistoryRetentionSettings {
    PoolHistoryRetentionSettings {
        terminal_run_age_ms: MAX_HISTORY_AGE_MS,
        max_terminal_runs: TERMINAL_RUN_SEEDS.len() as u32 + 1,
        binding_age_ms: Some(MAX_HISTORY_AGE_MS),
        max_bindings: Some(RETAINED_BINDINGS),
        capacity_sample_limit: 1,
    }
}

fn terminal_run(run_id: &str, updated_at_ms: i64) -> StoredAgentRun {
    StoredAgentRun {
        state: COMPLETED_STATE.to_owned(),
        required_isolation: DIRECT_PROCESS_ISOLATION.to_owned(),
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        disposition: NO_DISPOSITION.to_owned(),
        created_at_ms: updated_at_ms,
        updated_at_ms,
        ..StoredAgentRun::running(run_id, RUN_OWNER, 0, None)
    }
}

fn binding(run_id: &str, generation: i64, released_at_ms: Option<i64>) -> StoredModelPoolBinding {
    StoredModelPoolBinding {
        run_id: run_id.to_owned(),
        generation,
        account_id: ACCOUNT_ID.to_owned(),
        model: None,
        lane: None,
        vendor: None,
        version: None,
        taken_at_ms: Some(TAKEN_AT_MS),
        released_at_ms,
        limit_kind: None,
        limit_source: None,
        reset_kind: None,
        reset_at_ms: None,
    }
}

fn keyset_run_id(n: i64) -> String {
    format!("{n:032x}")
}

fn seed_released_bindings(fixture: &BusFixture) {
    let runs = TERMINAL_RUN_SEEDS.len() as i64;
    for (index, seed) in TERMINAL_RUN_SEEDS.iter().enumerate() {
        let run = AgentRunId::from_bytes([*seed; 16]).to_hex();
        fixture.put_run(&terminal_run(&run, RUN_UPDATED_AT_MS)).expect("terminal run");
        let bindings: Vec<StoredModelPoolBinding> = (1..=BINDINGS_PER_RUN)
            .map(|n| {
                let released_at_ms =
                    FIRST_RELEASE_MS + n * RELEASE_STEP_MS * runs + RELEASE_STEP_MS * index as i64;
                binding(&run, n, Some(released_at_ms))
            })
            .collect();
        fixture.put_model_pool_bindings(&bindings).expect("released bindings");
    }
}

fn bindings_of(fixture: &BusFixture) -> Vec<StoredModelPoolBinding> {
    fixture.model_pool_bindings().expect("binding population")
}

fn binding_count(fixture: &BusFixture) -> i64 {
    bindings_of(fixture).len() as i64
}

fn run_count(fixture: &BusFixture) -> i64 {
    fixture.runs().expect("run population").len() as i64
}

fn seeded_store(directory: &std::path::Path) -> (SqlStore, BusFixture) {
    let store = open_app_sql_store(directory).expect("store");
    let fixture = BusFixture::open(directory).expect("durable fixture");
    seed_released_bindings(&fixture);
    assert_eq!(binding_count(&fixture), SEEDED_BINDINGS);
    assert_eq!(run_count(&fixture), TERMINAL_RUN_SEEDS.len() as i64);
    store.set_pool_history_retention(settings()).expect("retention settings");
    (store, fixture)
}

#[test]
fn one_sweep_batch_over_a_150000_binding_history_removes_at_most_one_batch() {
    let directory = scratch();
    let (store, fixture) = seeded_store(directory.path());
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
        let after = binding_count(&fixture);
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
    assert_eq!(run_count(&fixture), TERMINAL_RUN_SEEDS.len() as i64);
}

#[test]
fn the_oldest_released_bindings_are_the_ones_removed() {
    let directory = scratch();
    let (store, fixture) = seeded_store(directory.path());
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
    let survivors = bindings_of(&fixture);
    let oldest_survivor = survivors
        .iter()
        .filter_map(|binding| binding.released_at_ms)
        .min()
        .expect("oldest survivor");
    assert_eq!(oldest_survivor, expected_oldest);
    let survivors = survivors.len() as i64;
    assert_eq!(survivors, SEEDED_BINDINGS - removed);
}

#[test]
fn an_unrelated_store_read_completes_while_sweeps_loop() {
    let directory = scratch();
    let (store, _fixture) = seeded_store(directory.path());
    let store = Arc::new(store);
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

fn seed_runs_with_blocked_sessions(fixture: &BusFixture) {
    for n in 1..=KEYSET_SEEDED_RUNS {
        fixture.put_run(&terminal_run(&keyset_run_id(n), n)).expect("terminal run");
    }
    for n in 1..=KEYSET_BLOCKED_RUNS {
        fixture
            .put_microvm_session(&StoredMicroVmSession {
                session_id: format!("session-{n}"),
                run_id: keyset_run_id(n),
                run_fence: 0,
                architecture: SESSION_ARCHITECTURE.to_owned(),
                isolation_class: SESSION_ISOLATION.to_owned(),
                state: READY_SESSION_STATE.to_owned(),
                guest_digest: "a".repeat(MICROVM_DIGEST_LENGTH),
                sidecar_digest: None,
                process_identity: SESSION_PROCESS.to_owned(),
                scratch_path: SESSION_SCRATCH.to_owned(),
                worktree_identity: SESSION_WORKTREE.to_owned(),
                created_at_ms: n,
                updated_at_ms: n,
                oauth_revoked_at_ms: None,
            })
            .expect("blocking session");
    }
}

#[test]
fn run_candidates_skip_blocked_runs_across_keyset_pages() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let fixture = BusFixture::open(directory.path()).expect("durable fixture");
    seed_runs_with_blocked_sessions(&fixture);
    assert_eq!(run_count(&fixture), KEYSET_SEEDED_RUNS);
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
    assert_eq!(run_count(&fixture), KEYSET_BLOCKED_RUNS);
    let survivors_outside_blocked_set = fixture
        .runs()
        .expect("run population")
        .into_iter()
        .filter(|run| run.updated_at_ms > KEYSET_BLOCKED_RUNS)
        .count();
    assert_eq!(survivors_outside_blocked_set, 0);
}

#[test]
fn unreleased_bindings_of_missing_runs_are_removed_one_batch_at_a_time() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let fixture = BusFixture::open(directory.path()).expect("durable fixture");
    let orphans: Vec<StoredModelPoolBinding> = (1..=ORPHAN_BINDINGS)
        .map(|n| binding(&keyset_run_id(n), ORPHAN_GENERATION, None))
        .collect();
    fixture.put_model_pool_bindings(&orphans).expect("orphan bindings");
    assert_eq!(binding_count(&fixture), ORPHAN_BINDINGS);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let first = runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            SWEEP_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("first sweep");
    assert!(first.has_more);
    assert_eq!(binding_count(&fixture), ORPHAN_BINDINGS - i64::from(AGENT_RETENTION_BATCH_MAX));
    runtime
        .block_on(store.sweep_configured_agent_retention(
            directory.path(),
            SWEEP_NOW_MS,
            AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("second sweep");
    assert_eq!(binding_count(&fixture), 0);
}
