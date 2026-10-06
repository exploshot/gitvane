use diesel::migration::MigrationSource;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    applied_migration_versions, open_in, revert_after, scratch, user_table_names,
};

const VERSION: &str = "00000000000039";
const LATEST_VERSION: &str = "00000000000084";
const PREVIOUS_VERSION: &str = "00000000000038";
const PREVIOUS_COUNT: usize = 38;
const MIGRATION_COUNT: usize = 82;
const TABLE: &str = "dropped_entity_change";

#[test]
fn dropped_entity_change_migration_is_versioned_and_reversible() {
    let migrations = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(migrations.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        migrations.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected: Vec<String> = (1..MIGRATION_COUNT)
        .map(|version| format!("{version:014}"))
        .chain([LATEST_VERSION.to_owned()])
        .collect();
    assert_eq!(versions, expected);
    assert_eq!(versions.last().map(String::as_str), Some(LATEST_VERSION));

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, VERSION);
    let before = user_table_names(&mut connection);
    assert!(before.len() > 1);
    assert!(before.iter().any(|name| name == TABLE));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert migration");
    assert_eq!(reverted.to_string(), VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() - 1);
    assert!(after.iter().all(|name| name != TABLE));
    let versions = applied_migration_versions(&mut connection);
    assert_eq!(versions.len(), PREVIOUS_COUNT);
    assert_eq!(versions.last().map(String::as_str), Some(PREVIOUS_VERSION));
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply migration");
    assert_eq!(reapplied.to_string(), VERSION);
    let mut restored = user_table_names(&mut connection);
    let mut expected_tables = before;
    restored.sort();
    expected_tables.sort();
    assert_eq!(restored, expected_tables);
}
