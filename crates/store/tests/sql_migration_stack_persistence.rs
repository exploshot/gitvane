// see NGG-369
mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;

use store::{StackProviderBindingDetails, StoredProviderKind, StoredProviderRequestState};

use crate::sql_support::{
    added_names, apply_next_migration, catalog, open_before_durable, open_in, revert_after,
    revert_through, scratch, seed_historical_stack, seeded_oid, stack, stack_edge,
    stack_import_record, stack_node, stack_operation, user_table_names, STACK_REPOSITORY_IDENTITY,
};

const STACK_VERSION: &str = "00000000000019";
const STACK_TABLE: &str = "stack";
const STACK_NODE_TABLE: &str = "stack_node";
const STACK_EDGE_TABLE: &str = "stack_edge";
const STACK_PROVIDER_BINDING_TABLE: &str = "stack_provider_binding";
const STACK_IMPORT_TABLE: &str = "stack_import";
const STACK_OPERATION_TABLE: &str = "stack_operation";
const STACK_OPERATION_STEP_TABLE: &str = "stack_operation_step";
const STACK_NATIVE_CHAIN_OVERRIDE_TABLE: &str = "stack_native_chain_override";
const MIGRATION_TABLES: [&str; 8] = [
    STACK_TABLE,
    STACK_NODE_TABLE,
    STACK_EDGE_TABLE,
    STACK_PROVIDER_BINDING_TABLE,
    STACK_IMPORT_TABLE,
    STACK_OPERATION_TABLE,
    STACK_OPERATION_STEP_TABLE,
    STACK_NATIVE_CHAIN_OVERRIDE_TABLE,
];
const INDEX_OBJECT_TYPE: &str = "index";
const STACK_REPOSITORY_IDENTITY_INDEX: &str = "stack_repository_identity";
const STACK_EDGE_PRIMARY_UNIQUE_INDEX: &str = "stack_edge_primary_unique";
const STACK_OPERATION_REPOSITORY_IDENTITY_INDEX: &str = "stack_operation_repository_identity";
const STACK_OPERATION_STACK_ID_INDEX: &str = "stack_operation_stack_id";

const STACK_INSERT: &str = "INSERT INTO stack \
     (id, repository_identity, trunk_branch, schema_version, provenance, discovered_provider, \
      created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";
const HISTORICAL_OPERATION_INSERT: &str = "INSERT INTO stack_operation \
     (id, stack_id, repository_identity, kind, state, created_at, updated_at) \
     VALUES ($1, $2, $3, 'restack', 'completed', 0, 0)";
const STACK_EDGE_INSERT: &str = "INSERT INTO stack_edge \
     (stack_id, child_branch, parent_branch, fork_oid, is_primary) VALUES ($1, $2, $3, $4, $5)";

fn index_names(connection: &mut SqliteConnection) -> Vec<String> {
    catalog::sqlite_master::table
        .filter(catalog::sqlite_master::object_type.eq(INDEX_OBJECT_TYPE))
        .select(catalog::sqlite_master::name)
        .load::<String>(connection)
        .expect("index listing")
}

fn insert_stack_row(
    connection: &mut SqliteConnection,
    id: &str,
    provenance: &str,
    discovered_provider: Option<&str>,
) -> QueryResult<usize> {
    diesel::sql_query(STACK_INSERT)
        .bind::<diesel::sql_types::Text, _>(id)
        .bind::<diesel::sql_types::Text, _>(STACK_REPOSITORY_IDENTITY)
        .bind::<diesel::sql_types::Text, _>("main")
        .bind::<diesel::sql_types::Integer, _>(1)
        .bind::<diesel::sql_types::Text, _>(provenance)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(discovered_provider)
        .bind::<diesel::sql_types::BigInt, _>(0)
        .bind::<diesel::sql_types::BigInt, _>(0)
        .execute(connection)
}

fn insert_stack_edge_row(
    connection: &mut SqliteConnection,
    stack_id: &str,
    child_branch: &str,
    parent_branch: &str,
    is_primary: bool,
) -> QueryResult<usize> {
    diesel::sql_query(STACK_EDGE_INSERT)
        .bind::<diesel::sql_types::Text, _>(stack_id)
        .bind::<diesel::sql_types::Text, _>(child_branch)
        .bind::<diesel::sql_types::Text, _>(parent_branch)
        .bind::<diesel::sql_types::Text, _>(seeded_oid_hex())
        .bind::<diesel::sql_types::Integer, _>(if is_primary { 1 } else { 0 })
        .execute(connection)
}

fn seeded_oid_hex() -> String {
    "40".repeat(20)
}

fn cascade_binding() -> StackProviderBindingDetails {
    StackProviderBindingDetails {
        provider: StoredProviderKind::GitHub,
        account_id: "acct-cascade".to_string(),
        remote_repository_id: "repo-cascade".to_string(),
        source_repository_id: None,
        change_request_number: 7,
        last_seen_head_oid: seeded_oid("06"),
        target_branch: "main".to_string(),
        state: StoredProviderRequestState::Open,
    }
}

#[test]
fn upgrading_adds_the_eight_stack_tables_and_supporting_indexes() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, STACK_VERSION);
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    assert!(!before.iter().any(|name| MIGRATION_TABLES.contains(&name.as_str())));

    assert_eq!(apply_next_migration(&mut connection), STACK_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() + MIGRATION_TABLES.len());
    let mut added = added_names(&after, &before);
    added.sort();
    let mut expected: Vec<String> = MIGRATION_TABLES.iter().map(|name| name.to_string()).collect();
    expected.sort();
    assert_eq!(added, expected);

    let indexes = index_names(&mut connection);
    assert!(!indexes.is_empty());
    assert!(indexes.iter().any(|name| name == STACK_REPOSITORY_IDENTITY_INDEX));
    assert!(indexes.iter().any(|name| name == STACK_EDGE_PRIMARY_UNIQUE_INDEX));
    assert!(indexes.iter().any(|name| name == STACK_OPERATION_REPOSITORY_IDENTITY_INDEX));
    assert!(indexes.iter().any(|name| name == STACK_OPERATION_STACK_ID_INDEX));
}

#[test]
fn the_stack_table_rejects_an_empty_id_and_a_provenance_discovered_provider_mismatch() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    assert!(insert_stack_row(&mut connection, "", "native", None).is_err());
    assert!(insert_stack_row(&mut connection, "stack-a", "native", Some("github")).is_err());
    assert!(insert_stack_row(&mut connection, "stack-b", "discovered", None).is_err());
    assert_eq!(
        insert_stack_row(&mut connection, "stack-c", "discovered", Some("github"))
            .expect("valid discovered row"),
        1
    );
    assert_eq!(
        store::sql_schema::stack::table.count().get_result::<i64>(&mut connection).expect("count"),
        1
    );
}

#[test]
fn the_stack_edge_table_rejects_a_self_referential_edge_and_a_second_primary_parent() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = stack(
        "stack-edges",
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        Vec::new(),
    );
    store::write_stack(&mut connection, &record).expect("stack written");

    assert!(
        insert_stack_edge_row(&mut connection, "stack-edges", "feature", "feature", true).is_err()
    );
    assert_eq!(
        insert_stack_edge_row(&mut connection, "stack-edges", "feature", "main", true)
            .expect("first primary parent"),
        1
    );
    assert!(
        insert_stack_edge_row(&mut connection, "stack-edges", "feature", "trunk", true).is_err()
    );
    assert_eq!(
        insert_stack_edge_row(&mut connection, "stack-edges", "feature", "trunk", false)
            .expect("second non-primary parent"),
        1
    );
}

#[test]
fn deleting_a_stack_cascades_children_but_the_operation_journal_survives_and_reverting_drops_tables(
) {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut feature = stack_node("feature", "02");
    feature.provider_binding = Some(cascade_binding());
    let mut record = stack(
        "stack-cascade",
        STACK_REPOSITORY_IDENTITY,
        vec![feature, stack_node("main", "03")],
        vec![stack_edge("feature", "main", true)],
    );
    record.provenance = store::StackProvenanceRecord::Imported;
    store::import_stack(&mut connection, &record, &stack_import_record())
        .expect("stack and import written");
    let operation = stack_operation(
        "stack-cascade",
        STACK_REPOSITORY_IDENTITY,
        store::StackOperationStateRecord::Completed,
        Vec::new(),
    );
    store::begin_stack_operation(&mut connection, &operation).expect("operation journaled");

    assert_eq!(
        store::sql_schema::stack_node::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("node count before delete"),
        2
    );
    assert_eq!(
        store::sql_schema::stack_edge::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("edge count before delete"),
        1
    );
    assert_eq!(
        store::sql_schema::stack_provider_binding::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("binding count before delete"),
        1
    );
    assert_eq!(
        store::sql_schema::stack_import::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("import count before delete"),
        1
    );

    let removed = store::delete_stack(&mut connection, "stack-cascade", STACK_REPOSITORY_IDENTITY)
        .expect("stack deleted");
    assert!(removed);

    assert_eq!(
        store::sql_schema::stack_node::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("node count"),
        0
    );
    assert_eq!(
        store::sql_schema::stack_edge::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("edge count"),
        0
    );
    assert_eq!(
        store::sql_schema::stack_provider_binding::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("binding count after delete"),
        0
    );
    assert_eq!(
        store::sql_schema::stack_import::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("import count after delete"),
        0
    );
    assert_eq!(
        store::sql_schema::stack::table
            .filter(store::sql_schema::stack::id.eq("stack-cascade"))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("stack count after delete"),
        0
    );
    assert_eq!(
        store::sql_schema::stack_operation::table
            .filter(store::sql_schema::stack_operation::id.eq(&operation.id))
            .count()
            .get_result::<i64>(&mut connection)
            .expect("operation row after cascade"),
        1
    );

    // see NGG-394: migration 24 refuses a downgrade, so the revert of the
    // stack tables runs on a database that predates it.
    let historical_directory = scratch();
    let mut historical = open_before_durable(historical_directory.path());
    seed_historical_stack(&mut historical, "stack-cascade", STACK_REPOSITORY_IDENTITY);
    let binding_oid = seeded_oid("06");
    let historical_binding = diesel::sql_query(
        "INSERT INTO stack_provider_binding (stack_id, branch_name, provider, account_id, \
         remote_repository_id, change_request_number, last_seen_head_oid, target_branch, state) \
         VALUES ('stack-cascade', 'feature', 'github', 'acct-cascade', 'repo-cascade', 7, ?, \
         'main', 'open')",
    )
    .bind::<diesel::sql_types::Text, _>(binding_oid.as_str())
    .execute(&mut historical)
    .expect("historical binding written");
    assert_eq!(historical_binding, 1);
    let journaled = diesel::sql_query(HISTORICAL_OPERATION_INSERT)
        .bind::<diesel::sql_types::Text, _>(operation.id.as_str())
        .bind::<diesel::sql_types::Text, _>("stack-cascade")
        .bind::<diesel::sql_types::Text, _>(STACK_REPOSITORY_IDENTITY)
        .execute(&mut historical)
        .expect("historical operation journaled");
    assert_eq!(journaled, 1);
    revert_after(&mut historical, STACK_VERSION);
    let seeded = user_table_names(&mut historical);
    assert!(MIGRATION_TABLES.iter().all(|table| seeded.iter().any(|name| name == table)));
    historical.revert_last_migration(store::MIGRATIONS).expect("revert stack migration");
    let reverted = user_table_names(&mut historical);
    assert_eq!(reverted.len() + MIGRATION_TABLES.len(), seeded.len());
    assert!(!reverted.iter().any(|name| MIGRATION_TABLES.contains(&name.as_str())));
}
