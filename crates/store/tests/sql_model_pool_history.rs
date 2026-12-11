use shared_types::agent_history::PoolHistoryRetentionSweepStatus;
use shared_types::agent_runtime::AgentRunId;
use shared_types::model_pool_history::ModelPoolObservability;
use store::open_app_sql_store;

use crate::sql_support::scratch;

fn close_owner(store: &store::SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");
}

const RUN_SEED: u8 = 61;
const OBSERVED_AT_MS: i64 = 10_000;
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
