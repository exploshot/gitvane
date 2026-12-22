#[path = "support/bus_seed.rs"]
mod bus_seed;
use bus_seed::{BusSeed, StoredAgentRun, StoredModelPoolBinding};

use crate::sql_support::scratch;
use shared_types::agent_history::PoolHistoryRetentionSettings;
use shared_types::agent_runtime::AgentRunId;
use store::{AGENT_RETENTION_BATCH_MAX, MAX_HISTORY_AGE_MS, SqlStore, open_app_sql_store};

const TERMINAL_RUN_SEEDS: [u8; 3] = [81, 82, 83];
const BINDINGS_PER_RUN: i64 = 1_000;
const SEEDED_BINDINGS: i64 = BINDINGS_PER_RUN * TERMINAL_RUN_SEEDS.len() as i64;
const RETAINED_BINDINGS: u32 = 2_000;
const RUN_UPDATED_AT_MS: i64 = 10_000;
const FIRST_RELEASE_MS: i64 = 20_000;
const RELEASE_STEP_MS: i64 = 3;
const SWEEP_NOW_MS: i64 = 100_000_000;
const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000001";
const TAKEN_AT_MS: i64 = 1;
const RUN_OWNER: &str = "owner";
const COMPLETED_STATE: &str = "completed";
const DIRECT_PROCESS_ISOLATION: &str = "direct_process";
const NO_DISPOSITION: &str = "none";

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

fn seed_released_bindings(fixture: &BusSeed) {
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

fn bindings_of(fixture: &BusSeed) -> Vec<StoredModelPoolBinding> {
    fixture.model_pool_bindings().expect("binding population")
}

fn binding_count(fixture: &BusSeed) -> i64 {
    bindings_of(fixture).len() as i64
}

fn run_count(fixture: &BusSeed) -> i64 {
    fixture.runs().expect("run population").len() as i64
}

fn seeded_store(directory: &std::path::Path) -> (SqlStore, BusSeed) {
    let store = open_app_sql_store(directory).expect("store");
    let fixture = BusSeed::open(directory).expect("durable fixture");
    seed_released_bindings(&fixture);
    assert_eq!(binding_count(&fixture), SEEDED_BINDINGS);
    assert_eq!(run_count(&fixture), TERMINAL_RUN_SEEDS.len() as i64);
    store.begin_pool_history_retention_sweep(settings()).expect("retention settings");
    (store, fixture)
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
