use shared_types::RepositorySettings;
use store::get_repository_settings;

use crate::sql_support::scratch;

fn repository(root: &tempfile::TempDir, name: &str) -> String {
    let common = root.path().join(name).join(".git");
    std::fs::create_dir_all(common.join("objects")).expect("objects");
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    common.to_str().expect("utf-8 path").to_owned()
}

fn put_repository_settings(
    store: &store::SqlStore,
    identity: &str,
    settings: RepositorySettings,
) -> shared_errors::Result<RepositorySettings> {
    store::update_repository_settings(store, identity, |current| {
        *current = settings;
        Ok(())
    })
}

#[test]
fn repository_settings_default_and_roundtrip_are_scoped_by_identity() {
    let directory = scratch();
    let repositories = scratch();
    let (repository_a, repository_b) =
        (repository(&repositories, "a"), repository(&repositories, "b"));
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    assert_eq!(
        get_repository_settings(&store, &repository_a).expect("default"),
        RepositorySettings::default()
    );
    assert_eq!(
        get_repository_settings(&store, &repository_b).expect("other default"),
        RepositorySettings::default()
    );

    let disabled =
        RepositorySettings { structural_merge_enabled: Some(false), ..Default::default() };
    assert_eq!(put_repository_settings(&store, &repository_a, disabled).expect("save"), disabled);
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");

    let reopened = store::open_app_sql_store(directory.path()).expect("reopen store");
    assert_eq!(get_repository_settings(&reopened, &repository_a).expect("reload"), disabled);
    assert_eq!(
        get_repository_settings(&reopened, &repository_b).expect("other repository"),
        RepositorySettings::default()
    );
}

#[test]
fn os_sandbox_opt_in_defaults_off_and_is_scoped_by_repository_identity() {
    let directory = scratch();
    let repositories = scratch();
    let (repository_a, repository_b) =
        (repository(&repositories, "a"), repository(&repositories, "b"));
    let store = store::open_app_sql_store(directory.path()).expect("open store");
    let opted_in =
        RepositorySettings { os_sandbox_agents_enabled: Some(true), ..Default::default() };
    assert!(!get_repository_settings(&store, &repository_a).expect("default").os_sandbox_agents());
    put_repository_settings(&store, &repository_a, opted_in).expect("save opt-in");
    assert_eq!(get_repository_settings(&store, &repository_a).expect("reload"), opted_in);
    assert!(
        !get_repository_settings(&store, &repository_b)
            .expect("other repository")
            .os_sandbox_agents()
    );
}

#[test]
fn settings_saved_by_one_store_are_read_by_a_concurrent_peer() {
    let directory = scratch();
    let repositories = scratch();
    let (repository_a, repository_b) =
        (repository(&repositories, "a"), repository(&repositories, "b"));
    let owner = store::open_app_sql_store(directory.path()).expect("open owner");
    let peer = store::open_peer_sql_store(directory.path()).expect("open peer");
    let saved = RepositorySettings {
        structural_merge_enabled: Some(false),
        os_sandbox_agents_enabled: Some(true),
        ..Default::default()
    };
    put_repository_settings(&owner, &repository_a, saved).expect("save");
    assert_eq!(get_repository_settings(&peer, &repository_a).expect("peer read"), saved);
    assert_eq!(
        get_repository_settings(&peer, &repository_b).expect("peer other"),
        RepositorySettings::default()
    );
}
