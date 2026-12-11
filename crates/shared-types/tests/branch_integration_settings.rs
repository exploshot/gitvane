use shared_types::{
    AppSettings, AppearanceAccent, AppearanceTheme, BranchIntegrationDefault,
    BranchIntegrationSettings, ContentWidth, SurfaceDensity,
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

#[test]
fn appearance_options_round_trip_with_spacious_density() {
    let mut settings = AppSettings::default();
    settings.appearance.density = SurfaceDensity::Spacious;
    settings.appearance.accent = AppearanceAccent::Amber;
    settings.appearance.font_size_px = 18;
    settings.appearance.content_width = ContentWidth::Readable;
    let encoded = serde_json::to_value(&settings).expect("encode appearance");
    assert_eq!(encoded["appearance"]["density"], "spacious");
    assert_eq!(encoded["appearance"]["accent"], "amber");
    assert_eq!(encoded["appearance"]["fontSizePx"], 18);
    assert_eq!(encoded["appearance"]["contentWidth"], "readable");
    let decoded = serde_json::from_value::<AppSettings>(encoded).expect("decode appearance");
    assert_eq!(decoded, settings);
}

#[test]
fn branch_integration_settings_round_trip_and_reject_unknown_operation() {
    let mut settings = AppSettings::default();
    settings.branch_integration.default_operation = BranchIntegrationDefault::Rebase;
    settings.branch_integration.show_choice_menu = false;
    let encoded = serde_json::to_value(&settings).expect("encode settings");
    assert_eq!(encoded["branchIntegration"]["defaultOperation"], "rebase");
    assert_eq!(encoded["branchIntegration"]["showChoiceMenu"], false);
    let decoded: AppSettings = serde_json::from_value(encoded.clone()).expect("decode settings");
    assert_eq!(decoded, settings);
    let mut invalid = encoded;
    invalid["branchIntegration"]["defaultOperation"] = serde_json::json!("eraseHistory");
    assert!(serde_json::from_value::<AppSettings>(invalid).is_err());
}
