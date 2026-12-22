use shared_types::{
    AppSettings, AppearanceAccent, AppearanceTheme, BranchIntegrationDefault,
    BranchIntegrationSettings, ContentWidth,
};

#[test]
fn existing_settings_decode_with_choice_menu_on() {
    let stored = serde_json::json!({
        "general": { "restoreSessionOnLaunch": true },
        "appearance": { "density": "compact" }
    });
    let settings: AppSettings = serde_json::from_value(stored).expect("decode old settings");
    assert_eq!(settings.branch_integration, BranchIntegrationSettings::default());
    assert_eq!(settings.appearance.theme, AppearanceTheme::System);
    assert_eq!(settings.appearance.accent, AppearanceAccent::Violet);
    assert_eq!(settings.appearance.font_size_px, 13);
    assert_eq!(
        settings.appearance.scale_percent,
        shared_types::durable::DEFAULT_INTERFACE_SCALE_PERCENT
    );
    assert_eq!(settings.appearance.content_width, ContentWidth::Fluid);
    assert_eq!(
        settings.branch_integration.default_operation,
        BranchIntegrationDefault::FastForwardOrMerge
    );
    assert!(settings.branch_integration.show_choice_menu);
    let mut themed = settings;
    themed.appearance.theme = AppearanceTheme::Light;
    let encoded = serde_json::to_value(&themed).expect("encode themed settings");
    assert_eq!(encoded["appearance"]["theme"], "light");
    let decoded = serde_json::from_value::<AppSettings>(encoded).expect("decode themed settings");
    assert_eq!(decoded.appearance.theme, AppearanceTheme::Light);
}
