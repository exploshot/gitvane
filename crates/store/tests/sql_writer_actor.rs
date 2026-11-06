use std::sync::Arc;
use std::time::{Duration, Instant};

use store::SqlStore;

use crate::sql_support::{repository, scratch};

const APP_DATA_CHILD: &str = "gitvane";
const LANE_HOLD: Duration = Duration::from_millis(1_500);
const READ_LATENCY_BOUND: Duration = Duration::from_millis(400);
const HOLD_START_SETTLE: Duration = Duration::from_millis(150);
const ENQUEUE_SETTLE: Duration = Duration::from_millis(60);
const FIRST_BATCH_HOLD: Duration = Duration::from_millis(400);
const SECOND_BATCH_HOLD: Duration = Duration::from_millis(60);
const INTERACTIVE_HOLD: Duration = Duration::from_millis(10);
const SEEDED_ROWS: usize = 1;
const MINIMUM_ROUND_TRIPS: u64 = 3;

async fn seeded_store(directory: &std::path::Path) -> Arc<SqlStore> {
    let store = store::open_app_sql_store(&directory.join(APP_DATA_CHILD)).expect("store opened");
    store.upsert_repository(repository()).await.expect("repository seeded");
    Arc::new(store)
}

#[tokio::test]
async fn a_read_is_served_while_the_interactive_lane_is_held() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(LANE_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;

    let started = Instant::now();
    let rows = store.list_repositories().await.expect("read served");
    let elapsed = started.elapsed();

    assert_eq!(rows.len(), SEEDED_ROWS);
    assert!(elapsed < READ_LATENCY_BOUND, "read took {elapsed:?}");
    assert!(!holder.is_finished());
    holder.await.expect("holder joined").expect("hold completed");
    assert!(store.dispatched_round_trips() >= MINIMUM_ROUND_TRIPS);
}

#[tokio::test]
async fn a_read_is_served_while_a_maintenance_job_runs() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(LANE_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;

    let started = Instant::now();
    let rows = store.list_repositories().await.expect("read served");
    let elapsed = started.elapsed();

    assert_eq!(rows.len(), SEEDED_ROWS);
    assert!(elapsed < READ_LATENCY_BOUND, "read took {elapsed:?}");
    assert!(!holder.is_finished());
    holder.await.expect("holder joined").expect("hold completed");
    assert!(store.dispatched_round_trips() >= MINIMUM_ROUND_TRIPS);
}

#[tokio::test]
async fn an_interactive_write_is_served_between_two_maintenance_batches() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let first_batch = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(FIRST_BATCH_HOLD).await })
    };
    tokio::time::sleep(HOLD_START_SETTLE).await;
    let second_batch = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_maintenance_lane(SECOND_BATCH_HOLD).await })
    };
    tokio::time::sleep(ENQUEUE_SETTLE).await;
    let interactive = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(INTERACTIVE_HOLD).await })
    };

    let first = first_batch.await.expect("first joined").expect("first batch completed");
    let second = second_batch.await.expect("second joined").expect("second batch completed");
    let interactive = interactive.await.expect("interactive joined").expect("write completed");

    assert!(first < interactive, "interactive write ran before the first batch finished");
    assert!(interactive < second, "interactive write waited behind the second batch");
}
