use git_engine::StructuralPolicy;
use shared_types::RepositorySettings;

#[test]
fn unknown_repository_uses_enabled_policy_until_a_setting_is_saved() {
    let directory = tempfile::tempdir().expect("fixture");
    let common = directory.path().join("repository-identity");
    std::fs::create_dir_all(common.join("objects")).expect("repository identity");
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    let store = store::open_app_sql_store(directory.path()).expect("store");

    let initial = workspace_runtime::repository_settings::read(&store, &common).expect("default");
    assert_eq!(initial, RepositorySettings::default());
    assert_eq!(
        workspace_runtime::repository_settings::policy(&store, &common).expect("default policy"),
        StructuralPolicy::Enabled
    );

    let disabled = workspace_runtime::repository_settings::execute(
        &store,
        &common,
        shared_types::repository_settings::RepositorySettingsOperation::SetStructuralMergeEnabled(
            false,
        ),
    )
    .expect("disable structural merge");
    assert!(!disabled.structural_merge());
    let loaded = workspace_runtime::repository_settings::read(&store, &common).expect("reload");
    assert_eq!(loaded, disabled);
    assert_eq!(
        workspace_runtime::repository_settings::policy(&store, &common).expect("saved policy"),
        StructuralPolicy::Disabled
    );
}
