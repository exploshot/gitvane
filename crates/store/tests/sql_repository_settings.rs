use diesel_migrations::MigrationHarness;
use shared_types::RepositorySettings;
use store::{MIGRATIONS, get_repository_settings, put_repository_settings};

use crate::sql_support::{open_in, scratch, user_table_names};

const SETTINGS_TABLE: &str = "repository_settings";
const SETTINGS_VERSION: &str = "00000000000117";
const REPOSITORY_A: &str = "/repo/a/.git";
const REPOSITORY_B: &str = "/repo/b/.git";

#[test]
fn os_sandbox_setting_migration_is_additive_and_reversible() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    assert!(before.iter().any(|name| name == SETTINGS_TABLE));

    crate::sql_support::revert_after(&mut connection, SETTINGS_VERSION);
    let before_settings = user_table_names(&mut connection);
    assert!(!before_settings.is_empty());
    assert!(before_settings.iter().any(|name| name == SETTINGS_TABLE));
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert settings migration");
    assert_eq!(reverted.to_string(), SETTINGS_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after, before_settings);

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply settings migration");
    assert_eq!(applied.to_string(), SETTINGS_VERSION);
    connection.run_pending_migrations(MIGRATIONS).expect("reapply later migrations");
    assert_eq!(user_table_names(&mut connection), before);
}

#[test]
fn repository_settings_default_and_roundtrip_are_scoped_by_identity() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    assert_eq!(
        get_repository_settings(&store, REPOSITORY_A).expect("default"),
        RepositorySettings::default()
    );
    assert_eq!(
        get_repository_settings(&store, REPOSITORY_B).expect("other default"),
        RepositorySettings::default()
    );

    let disabled =
        RepositorySettings { structural_merge_enabled: false, os_sandbox_agents_enabled: false };
    assert_eq!(put_repository_settings(&store, REPOSITORY_A, disabled).expect("save"), disabled);
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");

    let reopened = store::open_app_sql_store(directory.path()).expect("reopen store");
    assert_eq!(get_repository_settings(&reopened, REPOSITORY_A).expect("reload"), disabled);
    assert_eq!(
        get_repository_settings(&reopened, REPOSITORY_B).expect("other repository"),
        RepositorySettings::default()
    );
}

#[test]
fn os_sandbox_opt_in_defaults_off_and_is_scoped_by_repository_identity() {
    let directory = scratch();
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    let opted_in =
        RepositorySettings { structural_merge_enabled: true, os_sandbox_agents_enabled: true };
    assert!(
        !get_repository_settings(&store, REPOSITORY_A).expect("default").os_sandbox_agents_enabled
    );
    put_repository_settings(&store, REPOSITORY_A, opted_in).expect("save opt-in");
    assert_eq!(get_repository_settings(&store, REPOSITORY_A).expect("reload"), opted_in);
    assert!(
        !get_repository_settings(&store, REPOSITORY_B)
            .expect("other repository")
            .os_sandbox_agents_enabled
    );
}
