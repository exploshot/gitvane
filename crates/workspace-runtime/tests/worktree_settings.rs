use shared_types::AppSettings;
use workspace_runtime::operational_settings;

#[test]
fn worktree_settings_validate_before_persistence() {
    let root = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = AppSettings::default();
    settings.worktrees.default_parent_template = "/tmp/{repo}/{branch}".to_owned();
    settings.worktrees.branch_prefix = "task/".to_owned();
    settings.worktrees.prune_stale_on_open = true;
    operational_settings::save_app_settings(&store, &settings).expect("valid settings");
    assert_eq!(operational_settings::app_settings(&store).expect("loaded"), settings);
    settings.worktrees.default_parent_template = "../escape".to_owned();
    assert!(operational_settings::save_app_settings(&store, &settings).is_err());
    assert_ne!(operational_settings::app_settings(&store).expect("loaded"), settings);
}
