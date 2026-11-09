use diesel::deserialize::QueryableByName;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use store::{
    DURABLE_RECORD_LIST_LIMIT, RECORD_ID_LENGTH, RecordId, STACK_INCOMPLETE_OPERATION_LIST_LIMIT,
    StackGroup, StackOperationStateRecord, list_durable_record_keys_for_test,
};

use crate::sql_support::{
    STACK_REPOSITORY_IDENTITY, open_in, open_stack_engine, scratch, stack, stack_edge, stack_node,
    stack_operation,
};

const DURABLE_TABLE: &str = "durable_tracker_bindings";
const STACK_ID: &str = "row-bound-stack";
const SEEDED_DURABLE_ROWS: i64 = 5_000;
const SEEDED_STACK_ROWS: i64 = 300;

#[derive(QueryableByName)]
struct Population {
    #[diesel(sql_type = BigInt)]
    population: i64,
}

fn seed_durable_rows(connection: &mut diesel::SqliteConnection) -> i64 {
    diesel::sql_query(format!(
        "WITH RECURSIVE rows(number) AS (SELECT 0 UNION ALL SELECT number + 1 FROM rows WHERE number + 1 < {SEEDED_DURABLE_ROWS}) \
         INSERT INTO {DURABLE_TABLE} (record_key, payload) SELECT printf('target-%05d', number), x'01' FROM rows"
    ))
    .execute(connection)
    .expect("durable rows seeded");
    diesel::sql_query(format!("SELECT COUNT(*) AS population FROM {DURABLE_TABLE}"))
        .get_result::<Population>(connection)
        .expect("durable population read")
        .population
}

#[test]
fn durable_list_stops_at_its_row_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let population = seed_durable_rows(&mut connection);
    assert!(population >= SEEDED_DURABLE_ROWS);
    assert!(population > DURABLE_RECORD_LIST_LIMIT);

    let rows = list_durable_record_keys_for_test(&mut connection, DURABLE_TABLE, None)
        .expect("durable records listed");
    assert_eq!(rows.len(), usize::try_from(DURABLE_RECORD_LIST_LIMIT).expect("row limit"));
    assert_eq!(rows.first().map(String::as_str), Some("target-00000"));
}

#[test]
fn durable_prefix_list_stops_at_its_row_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let population = seed_durable_rows(&mut connection);
    assert!(population >= SEEDED_DURABLE_ROWS);
    assert!(population > DURABLE_RECORD_LIST_LIMIT);

    let rows = list_durable_record_keys_for_test(&mut connection, DURABLE_TABLE, Some("target-"))
        .expect("durable prefix records listed");
    assert_eq!(rows.len(), usize::try_from(DURABLE_RECORD_LIST_LIMIT).expect("row limit"));
    assert!(rows.iter().all(|key| key.starts_with("target-")));
}

#[test]
fn recoverable_stack_list_stops_at_its_row_limit() {
    let directory = scratch();
    let engine = open_stack_engine(directory.path());
    let group = StackGroup::new(&engine);
    let stack = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("feature", "base", true)],
    );
    group.write_stack(&stack).expect("stack seeded");

    let mut seeded = 0_i64;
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
        group.begin_stack_operation(&operation).expect("operation seeded");
        seeded += 1;
    }

    let population = seeded;
    assert!(population >= SEEDED_STACK_ROWS);
    assert!(population > STACK_INCOMPLETE_OPERATION_LIST_LIMIT);

    let refused = group
        .list_recoverable_stack_operations(STACK_REPOSITORY_IDENTITY)
        .expect_err("an overfull recoverable list is refused, not truncated");
    assert!(matches!(
        refused,
        shared_errors::Error::Store { operation, .. }
            if operation == "stack_group_list_recoverable_operations"
    ));
}
