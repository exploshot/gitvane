use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use store::{MIGRATIONS, sql_schema};

use crate::sql_support::{
    applied_migration_versions, legacy_count, legacy_execute, open_in, revert_after, scratch,
    user_table_names,
};

const RENAME_VERSION: &str = "00000000000132";
const PREVIOUS_VERSION: &str = "00000000000131";
const RENAMED_TABLES: [&str; 9] = [
    "multiplan",
    "multiplan_group",
    "multiplan_pr",
    "multiplan_dependency",
    "multiplan_question",
    "multiplan_decision",
    "multiplan_approval",
    "multiplan_read_mark",
    "multiplan_build_window",
];
const SEED_ROWS: &str = r#"
    INSERT INTO multiplan (id, title, revision, content_hash, repository_ids_json, created_at_ms, updated_at_ms)
    VALUES ('plan-1', 'Release', 1, 'plan-hash', '[]', 1, 2);
    INSERT INTO multiplan_group (id, multiplan_id, label, sort_order)
    VALUES ('group-1', 'plan-1', 'Foundation', 0);
    INSERT INTO multiplan_pr (id, multiplan_id, key, local_branch_ref, repository_id, group_id, title, status, ci, content_hash, steps_json, verify_checks_json, size, updated_at_ms)
    VALUES ('pr-1', 'plan-1', 'local-one', 'refs/heads/local-one', 'repository', 'group-1', 'First', 'waits-you', 'unknown', 'first-hash', '[]', '[]', 'S', 2);
"#;

#[test]
fn rename_migration_carries_rows_from_the_old_tables_into_the_new_ones() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert rename");
    assert_eq!(reverted.to_string(), RENAME_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.last().map(String::as_str), Some(PREVIOUS_VERSION));
    let before = user_table_names(&mut connection);
    assert!(RENAMED_TABLES.iter().all(|table| !before.iter().any(|name| name == table)));
    assert_eq!(legacy_count(&mut connection, "multiplan"), 0);

    connection.batch_execute(&crate::sql_support::legacy_sql(SEED_ROWS)).expect("seed old tables");
    assert_eq!(legacy_count(&mut connection, "multiplan_pr"), 1);

    let migrated = connection.run_next_migration(MIGRATIONS).expect("apply rename");
    assert_eq!(migrated.to_string(), RENAME_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len());
    assert!(RENAMED_TABLES.iter().all(|table| after.iter().any(|name| name == table)));
    let titles: Vec<String> = sql_schema::multiplan::table
        .select(sql_schema::multiplan::title)
        .load(&mut connection)
        .expect("renamed row");
    assert_eq!(titles, ["Release"]);
    let pr_plans: Vec<String> = sql_schema::multiplan_pr::table
        .select(sql_schema::multiplan_pr::multiplan_id)
        .load(&mut connection)
        .expect("renamed column");
    assert_eq!(pr_plans, ["plan-1"]);

    let restored = connection.revert_last_migration(MIGRATIONS).expect("revert rename again");
    assert_eq!(restored.to_string(), RENAME_VERSION);
    assert_eq!(legacy_count(&mut connection, "multiplan_pr"), 1);
    assert_eq!(legacy_execute(&mut connection, "DELETE FROM multiplan"), 1);
}
