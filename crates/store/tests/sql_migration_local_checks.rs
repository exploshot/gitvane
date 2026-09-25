mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::MIGRATIONS;

use crate::sql_support::{
    created_table_names, open_before_stack_binding_source_repository, scratch, user_table_names,
};

const LOCAL_CHECKS_VERSION: &str = "00000000000031";
const STEP_DISPATCH_VERSION: &str = "00000000000032";
const PROVIDER_REPOSITORY_CASE_VERSION: &str = "00000000000033";
const FROZEN_BRANCHES_VERSION: &str = "00000000000034";
const STRUCTURAL_RESOLUTION_VERSION: &str = "00000000000035";
const LOCAL_CHECKS_TABLES: [&str; 2] = ["local_check_definitions", "local_check_runs"];
const LOCAL_CHECKS_INDEX: &str = "local_check_runs_latest";
const UP_SQL: &str = include_str!("../migrations/00000000000031_local_checks/up.sql");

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

fn index_names(connection: &mut SqliteConnection) -> Vec<String> {
    use crate::sql_support::catalog::sqlite_master::dsl;

    dsl::sqlite_master
        .filter(dsl::object_type.eq("index"))
        .select(dsl::name)
        .load(connection)
        .expect("index names")
}

#[test]
fn local_checks_migration_drops_only_its_own_tables() {
    let mut declared = created_table_names(UP_SQL);
    declared.sort();
    let mut expected = LOCAL_CHECKS_TABLES.map(str::to_owned).to_vec();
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
    let before_revert = user_table_names(&mut connection);
    assert!(before_revert.len() > LOCAL_CHECKS_TABLES.len());
    for table in LOCAL_CHECKS_TABLES {
        assert!(before_revert.iter().any(|name| name == table), "{table} must exist once migrated");
    }
    let applied_indexes = index_names(&mut connection);
    assert!(!applied_indexes.is_empty(), "the migrated schema must contain indexes");
    assert!(applied_indexes.iter().any(|name| name == LOCAL_CHECKS_INDEX));

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert local checks");
    assert_eq!(reverted.to_string(), LOCAL_CHECKS_VERSION);
    let after_revert = user_table_names(&mut connection);
    for table in LOCAL_CHECKS_TABLES {
        assert!(!after_revert.iter().any(|name| name == table), "{table} must be dropped");
    }
    assert_eq!(after_revert.len(), before_revert.len() - LOCAL_CHECKS_TABLES.len());
    let surviving: Vec<&String> =
        before_revert.iter().filter(|name| !LOCAL_CHECKS_TABLES.contains(&name.as_str())).collect();
    assert!(!surviving.is_empty(), "the pre-existing schema must be non-empty");
    for table in surviving {
        assert!(after_revert.contains(table), "the down script must preserve {table}");
    }
    let reverted_indexes = index_names(&mut connection);
    assert!(!reverted_indexes.is_empty(), "the reverted schema must contain indexes");
    assert!(!reverted_indexes.iter().any(|name| name == LOCAL_CHECKS_INDEX));

    let reapplied = connection.run_next_migration(MIGRATIONS).expect("re-apply local checks");
    assert_eq!(reapplied.to_string(), LOCAL_CHECKS_VERSION);
    let reapplied_dispatch =
        connection.run_next_migration(MIGRATIONS).expect("re-apply dispatch states");
    assert_eq!(reapplied_dispatch.to_string(), STEP_DISPATCH_VERSION);
    let reapplied_case =
        connection.run_next_migration(MIGRATIONS).expect("re-apply provider repository case");
    assert_eq!(reapplied_case.to_string(), PROVIDER_REPOSITORY_CASE_VERSION);
    assert_eq!(user_table_names(&mut connection).len(), before_revert.len());
    for table in LOCAL_CHECKS_TABLES {
        assert_eq!(row_count(&mut connection, table), 0);
    }
    let reapplied_indexes = index_names(&mut connection);
    assert!(!reapplied_indexes.is_empty(), "the re-applied schema must contain indexes");
    assert!(reapplied_indexes.iter().any(|name| name == LOCAL_CHECKS_INDEX));
}
