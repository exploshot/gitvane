use diesel::deserialize::QueryableByName;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use store::engine::{RecordKey, TRACKER_BINDINGS};
use store::{
    DURABLE_RECORD_LIST_LIMIT, RECORD_ID_LENGTH, RecordId, STACK_INCOMPLETE_OPERATION_LIST_LIMIT,
    SqlStore, StackOperationStateRecord, count_raw_durable_blobs_for_test,
    list_raw_durable_blobs_for_test, list_recoverable_stack_operations, open_app_sql_store,
    put_raw_durable_blobs_for_test,
};

use crate::sql_support::{
    STACK_REPOSITORY_IDENTITY, open_in, scratch, stack, stack_edge, stack_node, stack_operation,
};

const STACK_ID: &str = "row-bound-stack";
const SEEDED_DURABLE_ROWS: usize = 5_000;
const SEEDED_STACK_ROWS: i64 = 300;
const KEY_PREFIX: &str = "target-";
const OTHER_PREFIX: &str = "other-";
const LIST_OPERATION: &str = "durable_list";
const TRACKER_BINDINGS_SUBJECT: &str = "durable.tracker_bindings";

#[derive(QueryableByName)]
struct Population {
    #[diesel(sql_type = BigInt)]
    population: i64,
}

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
fn durable_list_is_refused_beyond_its_row_limit() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("store");
    let population = seed_durable_rows(&store);
    assert!(population >= SEEDED_DURABLE_ROWS);
    assert!(population > usize::try_from(DURABLE_RECORD_LIST_LIMIT).expect("row limit"));

    let refused = list_raw_durable_blobs_for_test(&store, &TRACKER_BINDINGS, &RecordKey::new())
        .expect_err("an overfull durable list is refused, not truncated");
    assert!(matches!(
        refused,
        shared_errors::Error::Store { operation: LIST_OPERATION, table, .. }
            if table == TRACKER_BINDINGS_SUBJECT
    ));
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

#[test]
fn recoverable_stack_list_stops_at_its_row_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let stack = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    store::write_stack(&mut connection, &stack).expect("stack seeded");

    for index in 0..SEEDED_STACK_ROWS {
        let mut operation = stack_operation(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            StackOperationStateRecord::Paused { pauses: Vec::new() },
            Vec::new(),
        );
        operation.id = RecordId::parse(&format!("{index:0width$x}", width = RECORD_ID_LENGTH))
            .expect("operation id");
        operation.created_at_unix_ms += index;
        operation.updated_at_unix_ms += index;
        store::begin_stack_operation(&mut connection, &operation).expect("operation seeded");
    }

    let population = diesel::sql_query(
        "SELECT COUNT(*) AS population FROM stack_operation WHERE repository_identity = ?1 AND state = 'paused'",
    )
    .bind::<Text, _>(STACK_REPOSITORY_IDENTITY)
    .get_result::<Population>(&mut connection)
    .expect("recoverable population read")
    .population;
    assert!(population >= SEEDED_STACK_ROWS);
    assert!(population > STACK_INCOMPLETE_OPERATION_LIST_LIMIT);

    let refused = list_recoverable_stack_operations(&mut connection, STACK_REPOSITORY_IDENTITY)
        .expect_err("an overfull recoverable list is refused, not truncated");
    assert!(matches!(
        refused,
        shared_errors::Error::Store { operation, .. }
            if operation == "stack_operation_list_recoverable"
    ));
}
