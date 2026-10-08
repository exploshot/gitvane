use shared_types::{
    AppSettings, AppearanceTheme, BranchIntegrationDefault, BranchIntegrationSettings,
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
    assert_eq!(
        settings.branch_integration.default_operation,
        BranchIntegrationDefault::FastForwardOrMerge
    );
    assert!(settings.branch_integration.show_choice_menu);
}

#[test]
fn appearance_theme_round_trips_and_defaults_for_existing_settings() {
    let mut settings = AppSettings::default();
    settings.appearance.theme = AppearanceTheme::Light;
    let encoded = serde_json::to_value(&settings).expect("encode themed settings");
    assert_eq!(encoded["appearance"]["theme"], "light");
    let decoded = serde_json::from_value::<AppSettings>(encoded).expect("decode themed settings");
    assert_eq!(decoded.appearance.theme, AppearanceTheme::Light);

    let legacy = serde_json::json!({ "appearance": { "density": "compact" } });
    let decoded = serde_json::from_value::<AppSettings>(legacy).expect("decode legacy appearance");
    assert_eq!(decoded.appearance.theme, AppearanceTheme::System);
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
