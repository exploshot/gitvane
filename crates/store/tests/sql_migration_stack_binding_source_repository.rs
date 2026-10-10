use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    STACK_BINDING_SOURCE_REPOSITORY_VERSION, STACK_REPOSITORY_IDENTITY,
    open_before_stack_binding_source_repository, open_in, revert_after, scratch,
};

const STACK_ID: &str = "stack-fork-origin-migration";
const BRANCH: &str = "feature";
const SOURCE_REPOSITORY_ID: &str = "fork-2";

#[test]
fn old_binding_reads_as_same_repository_and_new_source_round_trips() {
    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    let old_columns: Vec<String> =
        diesel::sql_query("SELECT name FROM pragma_table_info('stack_provider_binding')")
            .load::<ColumnName>(&mut connection)
            .expect("old binding columns")
            .into_iter()
            .map(|column| column.name)
            .collect();
    assert!(!old_columns.is_empty());
    assert!(!old_columns.iter().any(|column| column == "source_repository_id"));

    diesel::sql_query(
        "INSERT INTO stack (id, repository_identity, trunk_branch, schema_version, \
         provenance, created_at, updated_at) VALUES (?, ?, 'main', 2, 'native', 1, 1)",
    )
    .bind::<diesel::sql_types::Text, _>(STACK_ID)
    .bind::<diesel::sql_types::Text, _>(STACK_REPOSITORY_IDENTITY)
    .execute(&mut connection)
    .expect("old stack row");
    diesel::sql_query("INSERT INTO stack_node (stack_id, branch_name, tip_oid) VALUES (?, ?, ?)")
        .bind::<diesel::sql_types::Text, _>(STACK_ID)
        .bind::<diesel::sql_types::Text, _>(BRANCH)
        .bind::<diesel::sql_types::Text, _>("a".repeat(40))
        .execute(&mut connection)
        .expect("old node row");
    diesel::sql_query(
        "INSERT INTO stack_edge (stack_id, child_branch, parent_branch, fork_oid, is_primary) \
         VALUES (?, ?, 'main', ?, 1)",
    )
    .bind::<diesel::sql_types::Text, _>(STACK_ID)
    .bind::<diesel::sql_types::Text, _>(BRANCH)
    .bind::<diesel::sql_types::Text, _>("b".repeat(40))
    .execute(&mut connection)
    .expect("old edge row");
    diesel::sql_query(
        "INSERT INTO stack_provider_binding (stack_id, branch_name, provider, account_id, \
         remote_repository_id, change_request_number, last_seen_head_oid, target_branch, state) \
         VALUES (?, ?, 'github', 'account-1', 'upstream-1', 7, ?, 'main', 'open')",
    )
    .bind::<diesel::sql_types::Text, _>(STACK_ID)
    .bind::<diesel::sql_types::Text, _>(BRANCH)
    .bind::<diesel::sql_types::Text, _>("a".repeat(40))
    .execute(&mut connection)
    .expect("old binding row");
    drop(connection);

    let mut connection = open_in(directory.path());
    let mut loaded = store::load_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("migrated stack read")
        .expect("migrated stack exists");
    assert_eq!(loaded.nodes.len(), 1);
    let binding = loaded.nodes[0].provider_binding.as_mut().expect("migrated binding exists");
    assert_eq!(binding.remote_repository_id, "upstream-1");
    assert_eq!(binding.source_repository_id, None);

    binding.source_repository_id = Some(SOURCE_REPOSITORY_ID.to_string());
    store::write_stack(&mut connection, &loaded).expect("fork source saved");
    let saved = store::load_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("fork source read")
        .expect("fork stack exists");
    assert_eq!(saved.nodes.len(), 1);
    let saved_binding = saved.nodes[0].provider_binding.as_ref().expect("fork binding exists");
    assert_eq!(saved_binding.source_repository_id.as_deref(), Some(SOURCE_REPOSITORY_ID));

    revert_after(&mut connection, STACK_BINDING_SOURCE_REPOSITORY_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert fork source");
    assert_eq!(reverted.to_string(), STACK_BINDING_SOURCE_REPOSITORY_VERSION);
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply fork source");
    assert_eq!(reapplied.to_string(), STACK_BINDING_SOURCE_REPOSITORY_VERSION);
    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    let after_reapply = store::load_stack(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("reapplied stack read")
        .expect("reapplied stack exists");
    assert_eq!(after_reapply.nodes.len(), 1);
    assert_eq!(
        after_reapply.nodes[0]
            .provider_binding
            .as_ref()
            .expect("binding exists")
            .source_repository_id,
        None
    );
}

#[derive(diesel::QueryableByName)]
struct ColumnName {
    #[diesel(sql_type = diesel::sql_types::Text)]
    name: String,
}
