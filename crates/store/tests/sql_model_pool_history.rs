use shared_types::agent_history::PoolHistoryRetentionSweepStatus;
use store::open_app_sql_store;

use crate::sql_support::scratch;

fn close_owner(store: &store::SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");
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
