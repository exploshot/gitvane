use store::engine::{RecordKey, TRACKER_BINDINGS};
use store::{
    DURABLE_RECORD_LIST_LIMIT, SqlStore, count_raw_durable_blobs_for_test,
    list_raw_durable_blobs_for_test, open_app_sql_store, put_raw_durable_blobs_for_test,
};
const SEEDED_DURABLE_ROWS: usize = 5_000;

const KEY_PREFIX: &str = "target-";
const OTHER_PREFIX: &str = "other-";
const LIST_OPERATION: &str = "durable_list";

fn seed_durable_rows(store: &SqlStore) -> usize {
    let entries: Vec<(RecordKey, String, Vec<u8>)> = (0..SEEDED_DURABLE_ROWS)
        .map(|number| {
            let key = format!("{KEY_PREFIX}{number:05}");
            (RecordKey::new().text(KEY_PREFIX).text(&key), key, vec![1])
        })
        .collect();
    put_raw_durable_blobs_for_test(store, &TRACKER_BINDINGS, &entries)
        .expect("durable rows seeded");
    count_raw_durable_blobs_for_test(store, &TRACKER_BINDINGS).expect("durable population read")
}

#[test]
fn durable_prefix_list_is_refused_beyond_its_row_limit_and_isolates_other_prefixes() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("store");
    let population = seed_durable_rows(&store);
    assert!(population > usize::try_from(DURABLE_RECORD_LIST_LIMIT).expect("row limit"));
    put_raw_durable_blobs_for_test(
        &store,
        &TRACKER_BINDINGS,
        &[(RecordKey::new().text(OTHER_PREFIX).text("a"), "a".to_owned(), vec![1])],
    )
    .expect("other row seeded");

    let refused = list_raw_durable_blobs_for_test(
        &store,
        &TRACKER_BINDINGS,
        &RecordKey::new().text(KEY_PREFIX),
    )
    .expect_err("an overfull prefix list is refused");
    assert!(matches!(refused, shared_errors::Error::Store { operation: LIST_OPERATION, .. }));
    let others = list_raw_durable_blobs_for_test(
        &store,
        &TRACKER_BINDINGS,
        &RecordKey::new().text(OTHER_PREFIX),
    )
    .expect("other prefix listed");
    assert_eq!(others.len(), 1);
    assert!(others.iter().all(|blob| blob.key == "a"));
}
