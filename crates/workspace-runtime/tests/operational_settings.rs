use shared_types::{AppSettings, BranchIntegrationDefault};
use workspace_runtime::operational_settings::{app_settings, save_app_settings};

#[test]
fn settings_round_trip_and_invalid_review_order_does_not_overwrite_saved_data() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = app_settings(&store).expect("defaults");
    assert_eq!(settings, AppSettings::default());
    settings.review_order.global.maximum_symbol_fanout += 1;
    settings.dependency_insights.offline_only = false;
    settings.dependency_insights.online_scan_enabled = true;
    settings.branch_integration.default_operation = BranchIntegrationDefault::Rebase;
    save_app_settings(&store, &settings).expect("save");
    drop(store);

    let store = store::open_app_sql_store(root.path()).expect("reopen");
    assert_eq!(app_settings(&store).expect("load"), settings);
    let mut invalid = settings.clone();
    invalid.review_order.version += 1;
    assert!(save_app_settings(&store, &invalid).is_err());
    assert_eq!(app_settings(&store).expect("unchanged"), settings);
}

#[test]
fn invalid_dependency_settings_are_not_persisted() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = AppSettings::default();
    settings.dependency_insights.sync_cadence_hours = 0;
    assert!(save_app_settings(&store, &settings).is_err());
    assert_eq!(app_settings(&store).expect("defaults"), AppSettings::default());
}
