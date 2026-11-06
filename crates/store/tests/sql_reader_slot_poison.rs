use shared_errors::Error;

use crate::sql_support::{repository, scratch};

const APP_DATA_CHILD: &str = "gitvane";

fn assert_reader_slot_poisoned<T: std::fmt::Debug>(outcome: Result<T, Error>) {
    match outcome {
        Err(Error::Store { detail, .. }) => assert_eq!(detail, store::READER_SLOT_POISONED),
        other => panic!("expected the reader slot poison error, got {other:?}"),
    }
}

#[tokio::test]
async fn a_poisoned_reader_slot_fails_reads_with_a_typed_error() {
    let directory = scratch();
    let store =
        store::open_app_sql_store(&directory.path().join(APP_DATA_CHILD)).expect("store opened");
    store.upsert_repository(repository()).await.expect("repository seeded");
    assert_eq!(store.list_repositories().await.expect("read before poison").len(), 1);

    store.poison_reader_slots().expect("reader slots poisoned");

    assert_reader_slot_poisoned(store.list_repositories().await);
}

#[tokio::test]
async fn a_poisoned_reader_slot_still_closes_the_store_and_reports_the_error() {
    let directory = scratch();
    let store =
        store::open_app_sql_store(&directory.path().join(APP_DATA_CHILD)).expect("store opened");
    store.upsert_repository(repository()).await.expect("repository seeded");
    store.poison_reader_slots().expect("reader slots poisoned");

    assert_reader_slot_poisoned(store.close().await);

    match store.upsert_repository(repository()).await {
        Err(Error::Store { detail, .. }) => assert_eq!(detail, store::CONNECTION_CLOSED),
        other => panic!("a write reached a store whose close reported poison: {other:?}"),
    }
}
