use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{open_in, revert_after, scratch};

const MIGRATION_VERSION: &str = "00000000000057";
const EXPECTED_REVIEW_MARK_COLUMNS_BEFORE: usize = 7;
const EXPECTED_REVIEW_MARK_COLUMNS_AFTER: usize = 8;

#[derive(diesel::QueryableByName)]
struct Column {
    #[diesel(sql_type = diesel::sql_types::Text)]
    name: String,
}

fn columns(connection: &mut SqliteConnection) -> Vec<String> {
    diesel::sql_query("PRAGMA table_info(review_mark)")
        .load::<Column>(connection)
        .expect("review mark columns")
        .into_iter()
        .map(|column| column.name)
        .collect()
}

#[test]
fn content_anchor_migration_adds_and_reverts_only_the_new_column() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, MIGRATION_VERSION);
    let after = columns(&mut connection);
    assert_eq!(after.len(), EXPECTED_REVIEW_MARK_COLUMNS_AFTER);
    assert!(after.iter().any(|name| name == "content_anchor"));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert content anchor");
    assert_eq!(reverted.to_string(), MIGRATION_VERSION);
    let before = columns(&mut connection);
    assert_eq!(before.len(), EXPECTED_REVIEW_MARK_COLUMNS_BEFORE);
    assert!(!before.iter().any(|name| name == "content_anchor"));
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("apply content anchor");
    assert_eq!(reapplied.to_string(), MIGRATION_VERSION);
    let again = columns(&mut connection);
    assert_eq!(again.len(), EXPECTED_REVIEW_MARK_COLUMNS_AFTER);
    assert!(again.iter().any(|name| name == "content_anchor"));
}
