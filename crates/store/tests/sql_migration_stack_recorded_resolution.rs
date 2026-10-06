use diesel::migration::MigrationSource;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    applied_migration_versions, created_table_names, migration_number, open_in, revert_after,
    scratch, user_table_names,
};

const RECORDED_RESOLUTION_VERSION: &str = "00000000000037";
const STACK_BINDING_SOURCE_REPOSITORY_VERSION: &str = "00000000000036";
const MIGRATION_COUNT: usize = 82;
const WAITING_MIGRATION_VERSION: &str = "00000000000084";
const RECORDED_RESOLUTION_TABLE: &str = "stack_recorded_resolution";
const UP_SQL: &str = include_str!("../migrations/00000000000037_stack_recorded_resolution/up.sql");

#[test]
fn stack_recorded_resolution_precedes_the_latest_gap_free_migration_and_drops_only_its_table() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        embedded.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected_versions: Vec<String> = (1..MIGRATION_COUNT)
        .map(|version| format!("{version:014}"))
        .chain([WAITING_MIGRATION_VERSION.to_owned()])
        .collect();
    assert_eq!(versions, expected_versions);
    assert_eq!(
        versions[migration_number(RECORDED_RESOLUTION_VERSION) - 1],
        RECORDED_RESOLUTION_VERSION
    );
    assert_eq!(created_table_names(UP_SQL), [RECORDED_RESOLUTION_TABLE]);

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, RECORDED_RESOLUTION_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), migration_number(RECORDED_RESOLUTION_VERSION));
    assert_eq!(applied.last().map(String::as_str), Some(RECORDED_RESOLUTION_VERSION));
    let before = user_table_names(&mut connection);
    assert!(before.len() > 1);
    assert!(before.iter().any(|name| name == RECORDED_RESOLUTION_TABLE));

    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert recorded resolution");
    assert_eq!(reverted.to_string(), RECORDED_RESOLUTION_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() - 1);
    assert!(after.iter().all(|name| name != RECORDED_RESOLUTION_TABLE));
    let remaining = applied_migration_versions(&mut connection);
    assert_eq!(remaining.len(), applied.len() - 1);
    assert_eq!(remaining.last().map(String::as_str), Some(STACK_BINDING_SOURCE_REPOSITORY_VERSION));

    let reapplied =
        connection.run_next_migration(MIGRATIONS).expect("re-apply recorded resolution");
    assert_eq!(reapplied.to_string(), RECORDED_RESOLUTION_VERSION);
    let restored = user_table_names(&mut connection);
    assert_eq!(restored.len(), before.len());
    assert!(restored.iter().any(|name| name == RECORDED_RESOLUTION_TABLE));
}
