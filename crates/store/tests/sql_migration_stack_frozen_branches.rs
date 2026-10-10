use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    STACK_BINDING_SOURCE_REPOSITORY_VERSION, STACK_REPOSITORY_IDENTITY, open_in, revert_after,
    scratch, stack, stack_node,
};

const MIGRATION_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";

#[test]
fn frozen_branch_migration_round_trips_rows_and_reverts_cleanly() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut record = stack(
        "frozen-migration",
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        Vec::new(),
    );
    record.frozen_branches.push("feature".to_string());
    store::write_stack(&mut connection, &record).expect("frozen stack written");
    drop(connection);
    let mut connection = open_in(directory.path());
    let loaded = store::load_stack(&mut connection, &record.id, STACK_REPOSITORY_IDENTITY)
        .expect("frozen stack loaded")
        .expect("frozen stack present");
    assert_eq!(loaded.frozen_branches, record.frozen_branches);

    revert_after(&mut connection, MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert frozen branches");
    assert_eq!(reverted.to_string(), MIGRATION_VERSION);
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply frozen branches");
    assert_eq!(reapplied.to_string(), MIGRATION_VERSION);
    let structural_reapplied =
        connection.run_next_migration(MIGRATIONS).expect("reapply structural resolution");
    assert_eq!(structural_reapplied.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let source_reapplied =
        connection.run_next_migration(MIGRATIONS).expect("reapply source repository");
    assert_eq!(source_reapplied.to_string(), STACK_BINDING_SOURCE_REPOSITORY_VERSION);
    connection.run_pending_migrations(MIGRATIONS).expect("apply later migrations");
    let loaded = store::load_stack(&mut connection, &record.id, STACK_REPOSITORY_IDENTITY)
        .expect("stack loaded after migration")
        .expect("stack present after migration");
    assert!(loaded.frozen_branches.is_empty());
}
