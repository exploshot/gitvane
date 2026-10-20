use shared_types::{AppSettings, AppearanceAccent, BranchIntegrationDefault, ContentWidth};
use workspace_runtime::operational_settings::{app_settings, save_app_settings};

#[tokio::test]
async fn settings_round_trip_and_invalid_review_order_does_not_overwrite_saved_data() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = app_settings(&store).expect("defaults");
    assert_eq!(settings, AppSettings::default());
    settings.review_order.global.maximum_symbol_fanout += 1;
    settings.dependency_insights.offline_only = false;
    settings.dependency_insights.online_scan_enabled = true;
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

#[test]
fn invalid_font_size_does_not_overwrite_saved_appearance() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let settings = AppSettings::default();
    save_app_settings(&store, &settings).expect("save defaults");
    let mut invalid = settings.clone();
    invalid.appearance.font_size_px = 19;
    assert!(save_app_settings(&store, &invalid).is_err());
    assert_eq!(app_settings(&store).expect("unchanged"), settings);
}

#[test]
fn interface_scale_round_trips_and_rejects_bounds_and_step() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = AppSettings::default();
    settings.appearance.scale_percent = 150;
    save_app_settings(&store, &settings).expect("save scale");
    assert_eq!(app_settings(&store).expect("read scale").appearance.scale_percent, 150);
    for scale in [70, 85, 210] {
        let mut invalid = settings.clone();
        invalid.appearance.scale_percent = scale;
        assert!(save_app_settings(&store, &invalid).is_err());
    }
    assert_eq!(app_settings(&store).expect("unchanged").appearance.scale_percent, 150);
}

#[test]
fn invalid_saved_font_size_is_an_unavailable_settings_error() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut invalid = AppSettings::default();
    invalid.appearance.font_size_px = 11;
    store::put_app_settings(&store, &invalid).expect("seed invalid saved settings");
    assert!(matches!(app_settings(&store), Err(shared_errors::Error::Validation { .. })));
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

#[test]
fn invalid_performance_and_keyboard_settings_are_not_persisted() {
    let root = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let mut settings = AppSettings::default();
    settings.performance.graph_page_size = 0;
    assert!(save_app_settings(&store, &settings).is_err());
    settings.performance = shared_types::PerformanceSettings::default();
    settings.keyboard.bindings.insert("unknown-binding".to_owned(), "Mod+KeyF".to_owned());
    assert!(save_app_settings(&store, &settings).is_err());
    assert_eq!(app_settings(&store).expect("defaults"), AppSettings::default());
}
