use shared_types::RepositorySettings;
use store::get_repository_settings;

use crate::sql_support::{put_repository_settings, scratch};

fn repository(root: &tempfile::TempDir, name: &str) -> String {
    let common = root.path().join(name).join(".git");
    std::fs::create_dir_all(common.join("objects")).expect("objects");
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    common.to_str().expect("utf-8 path").to_owned()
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
fn retired_agent_setting_remains_readable_in_json_and_repository_files() {
    let settings: RepositorySettings =
        serde_json::from_str(r#"{"structuralMergeEnabled":false,"osSandboxAgentsEnabled":true}"#)
            .expect("old JSON settings");
    assert_eq!(settings.structural_merge_enabled, Some(false));
    assert_eq!(settings.reserved_agent_isolation, None);
    let json = serde_json::to_value(settings).expect("current JSON");
    assert!(json.get("osSandboxAgentsEnabled").is_none());
    let directory = scratch();
    let repositories = scratch();
    let identity = repository(&repositories, "legacy");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let path = store::repository_settings_path(&store, &identity).expect("settings path");
    std::fs::create_dir_all(path.parent().expect("settings directory")).expect("directory");
    std::fs::write(
        &path,
        "version = 4\nstructuralMergeEnabled = false\nosSandboxAgentsEnabled = true\n",
    )
    .expect("old repository file");
    assert_eq!(get_repository_settings(&store, &identity).expect("old settings file"), settings);
}
