use shared_types::RepositorySettings;
use store::{get_repository_settings, put_repository_settings};

use crate::sql_support::scratch;

const REPOSITORY_A: &str = "/repo/a/.git";
const REPOSITORY_B: &str = "/repo/b/.git";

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
        RepositorySettings { structural_merge_enabled: Some(false), ..Default::default() };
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
        RepositorySettings { os_sandbox_agents_enabled: Some(true), ..Default::default() };
    assert!(!get_repository_settings(&store, REPOSITORY_A).expect("default").os_sandbox_agents());
    put_repository_settings(&store, REPOSITORY_A, opted_in).expect("save opt-in");
    assert_eq!(get_repository_settings(&store, REPOSITORY_A).expect("reload"), opted_in);
    assert!(
        !get_repository_settings(&store, REPOSITORY_B)
            .expect("other repository")
            .os_sandbox_agents()
    );
}

#[test]
fn settings_saved_by_one_store_are_read_by_a_concurrent_peer() {
    let directory = scratch();
    let owner = store::open_app_sql_store(directory.path()).expect("open owner");
    let peer = store::open_peer_sql_store(directory.path()).expect("open peer");
    let saved = RepositorySettings {
        structural_merge_enabled: Some(false),
        os_sandbox_agents_enabled: Some(true),
        ..Default::default()
    };
    put_repository_settings(&owner, REPOSITORY_A, saved).expect("save");
    assert_eq!(get_repository_settings(&peer, REPOSITORY_A).expect("peer read"), saved);
    assert_eq!(
        get_repository_settings(&peer, REPOSITORY_B).expect("peer other"),
        RepositorySettings::default()
    );
}
