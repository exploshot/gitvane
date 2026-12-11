use shared_types::{AppSettings, DiffLayout};

#[test]
fn diff_layout_defaults_for_existing_documents_and_round_trips() {
    let mut old = serde_json::to_value(AppSettings::default()).expect("settings JSON");
    old.as_object_mut().expect("settings object").remove("diffLayout");
    let restored: AppSettings = serde_json::from_value(old).expect("old settings document");
    assert_eq!(restored.diff_layout, DiffLayout::Unified);

    let mut settings = restored;
    settings.diff_layout = DiffLayout::Split;
    let encoded = serde_json::to_value(settings).expect("encoded settings");
    assert_eq!(encoded["diffLayout"], "split");
    let decoded: AppSettings = serde_json::from_value(encoded).expect("decoded settings");
    assert_eq!(decoded.diff_layout, DiffLayout::Split);
}
