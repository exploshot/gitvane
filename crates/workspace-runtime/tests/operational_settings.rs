use shared_types::{AppSettings, AppearanceAccent, BranchIntegrationDefault, ContentWidth};
use workspace_runtime::operational_settings::{app_settings, save_app_settings};

#[tokio::test]
async fn settings_round_trip_and_invalid_review_order_does_not_overwrite_saved_data() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = app_settings(&store).expect("defaults");
    assert_eq!(settings, AppSettings::default());
    settings.review_order.global.maximum_symbol_fanout += 1;
    settings.dependency_insights.network_mode = shared_types::DependencyNetworkMode::Offline;
    settings.branch_integration.default_operation = BranchIntegrationDefault::Rebase;
    settings.appearance.accent = AppearanceAccent::Blue;
    settings.appearance.font_size_px = 18;
    settings.appearance.content_width = ContentWidth::Readable;
    save_app_settings(&store, &settings).expect("save");
    store.close().await.expect("close owner");

    let store = store::open_app_sql_store(root.path()).expect("reopen");
    assert_eq!(app_settings(&store).expect("load"), settings);
    let mut invalid = settings.clone();
    invalid.review_order.version += 1;
    assert!(save_app_settings(&store, &invalid).is_err());
    assert_eq!(app_settings(&store).expect("unchanged"), settings);
}
