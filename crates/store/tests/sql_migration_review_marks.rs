mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    created_table_names, open_before_stack_binding_source_repository, scratch, user_table_names,
};

const REVIEW_MARKS_VERSION: &str = "00000000000030";
const REVIEW_MARKS_TABLES: [&str; 2] = ["review_mark_head", "review_mark"];
const REVIEW_MARKS_TRIGGER: &str = "review_mark_head_advanced";
const LOCAL_CHECKS_VERSION: &str = "00000000000031";
const STEP_DISPATCH_VERSION: &str = "00000000000032";
const PROVIDER_REPOSITORY_CASE_VERSION: &str = "00000000000033";
const FROZEN_BRANCHES_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";
const LOCAL_CHECKS_TABLES: [&str; 2] = ["local_check_definitions", "local_check_runs"];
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
fn review_marks_migration_drops_only_its_own_tables() {
    let mut declared = created_table_names(UP_SQL);
    declared.sort();
    let mut expected = REVIEW_MARKS_TABLES.map(str::to_owned).to_vec();
    expected.sort();
    assert_eq!(declared, expected);

    let directory = scratch();
    let mut connection = open_before_stack_binding_source_repository(directory.path());
    let reverted_structural =
        connection.revert_last_migration(MIGRATIONS).expect("revert structural resolution");
    assert_eq!(reverted_structural.to_string(), STRUCTURAL_RESOLUTION_VERSION);
    let reverted_frozen =
        connection.revert_last_migration(MIGRATIONS).expect("revert frozen branches");
    assert_eq!(reverted_frozen.to_string(), FROZEN_BRANCHES_VERSION);
    let reverted_case =
        connection.revert_last_migration(MIGRATIONS).expect("revert provider repository case");
    assert_eq!(reverted_case.to_string(), PROVIDER_REPOSITORY_CASE_VERSION);
    let reverted_dispatch =
        connection.revert_last_migration(MIGRATIONS).expect("revert dispatch states");
    assert_eq!(reverted_dispatch.to_string(), STEP_DISPATCH_VERSION);
    let before_local_checks_revert = user_table_names(&mut connection);
    assert!(before_local_checks_revert.len() > LOCAL_CHECKS_TABLES.len());
    for table in LOCAL_CHECKS_TABLES {
        assert!(before_local_checks_revert.iter().any(|name| name == table));
    }
    let reverted_local_checks =
        connection.revert_last_migration(MIGRATIONS).expect("revert local checks");
    assert_eq!(reverted_local_checks.to_string(), LOCAL_CHECKS_VERSION);
    let after_local_checks_revert = user_table_names(&mut connection);
    assert_eq!(
        after_local_checks_revert.len(),
        before_local_checks_revert.len() - LOCAL_CHECKS_TABLES.len()
    );
    for table in LOCAL_CHECKS_TABLES {
        assert!(!after_local_checks_revert.iter().any(|name| name == table));
    }
    let surviving_local_checks: Vec<&String> = before_local_checks_revert
        .iter()
        .filter(|name| !LOCAL_CHECKS_TABLES.contains(&name.as_str()))
        .collect();
    assert!(!surviving_local_checks.is_empty());
    for table in surviving_local_checks {
        assert!(after_local_checks_revert.contains(table));
    }

    let before_revert = after_local_checks_revert;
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
    let reapplied_local_checks =
        connection.run_next_migration(MIGRATIONS).expect("re-apply local checks");
    assert_eq!(reapplied_local_checks.to_string(), LOCAL_CHECKS_VERSION);
    let reapplied_dispatch =
        connection.run_next_migration(MIGRATIONS).expect("re-apply dispatch states");
    assert_eq!(reapplied_dispatch.to_string(), STEP_DISPATCH_VERSION);
    let reapplied_case =
        connection.run_next_migration(MIGRATIONS).expect("re-apply provider repository case");
    assert_eq!(reapplied_case.to_string(), PROVIDER_REPOSITORY_CASE_VERSION);
    assert_eq!(user_table_names(&mut connection).len(), before_local_checks_revert.len());
    for table in REVIEW_MARKS_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
    for table in LOCAL_CHECKS_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
    let reapplied_triggers = trigger_names(&mut connection);
    assert!(!reapplied_triggers.is_empty(), "the re-applied schema must contain triggers");
    assert!(reapplied_triggers.iter().any(|name| name == REVIEW_MARKS_TRIGGER));
}
