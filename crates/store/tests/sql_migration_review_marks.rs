mod sql_support;

use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{created_table_names, open_in, scratch, user_table_names};

const REVIEW_MARKS_VERSION: &str = "00000000000030";
const REVIEW_MARKS_TABLES: [&str; 2] = ["review_mark_head", "review_mark"];
const REVIEW_MARKS_TRIGGER: &str = "review_mark_head_advanced";
const MIGRATION_COUNT: usize = 30;
const UP_SQL: &str = include_str!("../migrations/00000000000030_review_marks/up.sql");

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

fn row_count(connection: &mut SqliteConnection, table: &str) -> i64 {
    diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table}"))
        .get_result::<Count>(connection)
        .expect("row count query")
        .count
}

fn trigger_names(connection: &mut SqliteConnection) -> Vec<String> {
    use crate::sql_support::catalog::sqlite_master::dsl;

    dsl::sqlite_master
        .filter(dsl::object_type.eq("trigger"))
        .select(dsl::name)
        .load(connection)
        .expect("trigger names")
}

#[test]
fn review_marks_is_the_latest_gap_free_migration_and_reverts_cleanly() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT, "the embedded migration set is populated");
    let versions: Vec<String> =
        embedded.iter().map(|migration| migration.name().version().to_string()).collect();
    let expected_versions: Vec<String> =
        (1..=MIGRATION_COUNT).map(|version| format!("{version:014}")).collect();
    assert_eq!(versions, expected_versions, "embedded migrations must be gap-free");
    assert_eq!(versions[MIGRATION_COUNT - 1], REVIEW_MARKS_VERSION);

    let mut declared = created_table_names(UP_SQL);
    declared.sort();
    let mut expected = REVIEW_MARKS_TABLES.map(str::to_owned).to_vec();
    expected.sort();
    assert_eq!(declared, expected);

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let before_revert = user_table_names(&mut connection);
    assert!(before_revert.len() > REVIEW_MARKS_TABLES.len());
    for table in REVIEW_MARKS_TABLES {
        assert!(before_revert.iter().any(|name| name == table), "{table} must exist once migrated");
    }
    let applied_triggers = trigger_names(&mut connection);
    assert!(!applied_triggers.is_empty(), "the migrated schema must contain triggers");
    assert!(applied_triggers.iter().any(|name| name == REVIEW_MARKS_TRIGGER));

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert review marks");
    assert_eq!(reverted.to_string(), REVIEW_MARKS_VERSION);
    let after_revert = user_table_names(&mut connection);
    for table in REVIEW_MARKS_TABLES {
        assert!(!after_revert.iter().any(|name| name == table), "{table} must be dropped");
    }
    assert_eq!(after_revert.len(), before_revert.len() - REVIEW_MARKS_TABLES.len());
    let surviving: Vec<&String> =
        before_revert.iter().filter(|name| !REVIEW_MARKS_TABLES.contains(&name.as_str())).collect();
    assert!(!surviving.is_empty(), "the pre-existing schema must be non-empty");
    for table in surviving {
        assert!(after_revert.contains(table), "the down script must preserve {table}");
    }
    let reverted_triggers = trigger_names(&mut connection);
    assert!(!reverted_triggers.is_empty(), "the reverted schema must contain triggers");
    assert!(!reverted_triggers.iter().any(|name| name == REVIEW_MARKS_TRIGGER));

    let reapplied = connection.run_next_migration(MIGRATIONS).expect("re-apply review marks");
    assert_eq!(reapplied.to_string(), REVIEW_MARKS_VERSION);
    assert_eq!(user_table_names(&mut connection).len(), before_revert.len());
    for table in REVIEW_MARKS_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
    let reapplied_triggers = trigger_names(&mut connection);
    assert!(!reapplied_triggers.is_empty(), "the re-applied schema must contain triggers");
    assert!(reapplied_triggers.iter().any(|name| name == REVIEW_MARKS_TRIGGER));
}
