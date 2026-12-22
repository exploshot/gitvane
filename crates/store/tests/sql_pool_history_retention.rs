#[path = "support/bus_seed.rs"]
mod bus_seed;
use bus_seed::{BusSeed, StoredAgentRun, StoredModelPoolBinding};

use shared_types::agent_history::{AgentRetentionSweep, PoolHistoryRetentionSettings};
use shared_types::agent_runtime::AgentRunId;
use store::{SqlStore, open_app_sql_store};

use crate::sql_support::scratch;

const RUN_SEED: u8 = 61;
const ACTIVE_RUN_SEED: u8 = 62;
const RECENT_RUN_SEED: u8 = 63;
const OBSERVED_AT_MS: i64 = 10_000;
const CONFIGURED_RUN_AGE_MS: i64 = 20_000;
const CONFIGURED_BINDING_AGE_MS: i64 = 5;
const CONFIGURED_BINDING_COUNT: u32 = 2;
const CONFIGURED_SAMPLE_COUNT: u32 = 2;
const CONFIGURED_MAX_TERMINAL_RUNS: u32 = 10;
const CONFIGURED_NOW_MS: i64 = 20_000;
const BINDING_TIMES: [i64; 4] = [19_990, 19_991, 19_992, 19_999];
const FIRST_GENERATION: i64 = 1;
const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000001";
const RUN_OWNER: &str = "owner";
const COMPLETED_STATE: &str = "completed";
const DIRECT_PROCESS_ISOLATION: &str = "direct_process";
const NO_DISPOSITION: &str = "none";
const RUN_BINDING_BATCH_LIMIT: u32 = 2;
const RUN_BINDING_HISTORY_COUNT: i64 = 5;
const RUN_LIMIT_BEFORE_DECREASE: u32 = 2;
const RUN_LIMIT_AFTER_DECREASE: u32 = 1;
const SWEEP_BATCH_ONE: u32 = 1;

fn configured_settings() -> PoolHistoryRetentionSettings {
    PoolHistoryRetentionSettings {
        terminal_run_age_ms: CONFIGURED_RUN_AGE_MS,
        max_terminal_runs: CONFIGURED_MAX_TERMINAL_RUNS,
        binding_age_ms: Some(CONFIGURED_BINDING_AGE_MS),
        max_bindings: Some(CONFIGURED_BINDING_COUNT),
        capacity_sample_limit: CONFIGURED_SAMPLE_COUNT,
    }
}

fn run_id(seed: u8) -> String {
    AgentRunId::from_bytes([seed; 16]).to_hex()
}

fn active_run(seed: u8) -> StoredAgentRun {
    StoredAgentRun {
        created_at_ms: OBSERVED_AT_MS,
        updated_at_ms: OBSERVED_AT_MS,
        ..StoredAgentRun::running(&run_id(seed), RUN_OWNER, 0, None)
    }
}

fn terminal_run(seed: u8, updated_at_ms: i64) -> StoredAgentRun {
    StoredAgentRun {
        state: COMPLETED_STATE.to_owned(),
        required_isolation: DIRECT_PROCESS_ISOLATION.to_owned(),
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        disposition: NO_DISPOSITION.to_owned(),
        created_at_ms: updated_at_ms,
        updated_at_ms,
        ..StoredAgentRun::running(&run_id(seed), RUN_OWNER, 0, None)
    }
}

fn binding(seed: u8, generation: i64, released_at_ms: Option<i64>) -> StoredModelPoolBinding {
    StoredModelPoolBinding {
        run_id: run_id(seed),
        generation,
        account_id: ACCOUNT_ID.to_owned(),
        model: None,
        lane: None,
        vendor: None,
        version: None,
        taken_at_ms: Some(BINDING_TIMES[0] - 1),
        released_at_ms,
        limit_kind: None,
        limit_source: None,
        reset_kind: None,
        reset_at_ms: None,
    }
}

fn generations_of(fixture: &BusSeed, seed: u8) -> Vec<i64> {
    let run = run_id(seed);
    let mut generations: Vec<i64> = fixture
        .model_pool_bindings()
        .expect("binding population")
        .into_iter()
        .filter(|binding| binding.run_id == run)
        .map(|binding| binding.generation)
        .collect();
    generations.sort_unstable();
    generations
}

fn open_with(directory: &std::path::Path) -> (SqlStore, BusSeed, tokio::runtime::Runtime) {
    let store = open_app_sql_store(directory).expect("store");
    let fixture = BusSeed::open(directory).expect("durable fixture");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    (store, fixture, runtime)
}

fn sweep(
    runtime: &tokio::runtime::Runtime,
    store: &SqlStore,
    directory: &std::path::Path,
    batch_limit: u32,
) -> AgentRetentionSweep {
    runtime
        .block_on(store.sweep_configured_agent_retention(directory, CONFIGURED_NOW_MS, batch_limit))
        .expect("configured sweep")
}

fn seed_active_binding_history(fixture: &BusSeed) {
    fixture.put_run(&active_run(ACTIVE_RUN_SEED)).expect("active run");
    let bindings = [
        binding(ACTIVE_RUN_SEED, FIRST_GENERATION, Some(BINDING_TIMES[0])),
        binding(ACTIVE_RUN_SEED, FIRST_GENERATION + 1, Some(BINDING_TIMES[3])),
        binding(ACTIVE_RUN_SEED, FIRST_GENERATION + 2, None),
    ];
    fixture.put_model_pool_bindings(&bindings).expect("active binding history");
    assert_eq!(generations_of(fixture, ACTIVE_RUN_SEED).len(), bindings.len());
}

fn assert_recent_and_live_bindings(fixture: &BusSeed) {
    assert_eq!(
        generations_of(fixture, ACTIVE_RUN_SEED),
        [FIRST_GENERATION + 1, FIRST_GENERATION + 2]
    );
}

#[test]
fn count_only_retention_prunes_released_active_bindings_but_preserves_live_binding() {
    let directory = scratch();
    let (store, fixture, runtime) = open_with(directory.path());
    seed_active_binding_history(&fixture);
    let settings = PoolHistoryRetentionSettings {
        binding_age_ms: None,
        max_bindings: Some(1),
        ..configured_settings()
    };
    store.begin_pool_history_retention_sweep(settings).expect("count-only retention");
    let outcome = sweep(&runtime, &store, directory.path(), SWEEP_BATCH_ONE);
    assert_eq!(outcome.removed_runs, 0);
    assert!(!outcome.has_more);
    assert_recent_and_live_bindings(&fixture);
}

#[test]
fn run_retention_deletes_unreleased_bindings_in_batches_before_deleting_the_run() {
    let directory = scratch();
    let (store, fixture, runtime) = open_with(directory.path());
    fixture.put_run(&terminal_run(RUN_SEED, OBSERVED_AT_MS)).expect("expired run");
    fixture.put_run(&terminal_run(RECENT_RUN_SEED, OBSERVED_AT_MS + 1)).expect("retained run");
    let bindings: Vec<StoredModelPoolBinding> = (1..=RUN_BINDING_HISTORY_COUNT)
        .map(|generation| binding(RUN_SEED, generation, None))
        .collect();
    fixture.put_model_pool_bindings(&bindings).expect("unreleased bindings");
    let original = PoolHistoryRetentionSettings {
        terminal_run_age_ms: CONFIGURED_RUN_AGE_MS,
        max_terminal_runs: RUN_LIMIT_BEFORE_DECREASE,
        binding_age_ms: None,
        max_bindings: None,
        ..configured_settings()
    };
    store.begin_pool_history_retention_sweep(original).expect("original run limit");
    store
        .begin_pool_history_retention_sweep(PoolHistoryRetentionSettings {
            max_terminal_runs: RUN_LIMIT_AFTER_DECREASE,
            ..original
        })
        .expect("lower run limit");
    let retained = run_id(RECENT_RUN_SEED);
    let mut visited = 0;
    for (remaining_bindings, remaining_runs, has_more) in
        [(3, 2, true), (1, 2, true), (0, 1, false)]
    {
        let outcome = sweep(&runtime, &store, directory.path(), RUN_BINDING_BATCH_LIMIT);
        assert_eq!(outcome.has_more, has_more);
        assert_eq!(generations_of(&fixture, RUN_SEED).len(), remaining_bindings);
        let runs = fixture.runs().expect("run population");
        assert_eq!(runs.len(), remaining_runs);
        assert!(runs.iter().any(|run| run.run_id == retained));
        visited += 1;
    }
    assert_eq!(visited, 3);
}
