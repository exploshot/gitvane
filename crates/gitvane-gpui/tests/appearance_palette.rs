use gitvane_gpui::shortcuts::{OPEN_SHORTCUTS_ID, Platform, ShortcutRegistry};
use gitvane_gpui::theme::resolve;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::durable::{
    AppearanceAccent, AppearanceSettings, AppearanceTheme, KeyboardSettings, SurfaceDensity,
};
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind};

const THEME_KEY: &str = "appearance.theme";
const ACCENT_KEY: &str = "appearance.accent";

fn variants<T>(key: &str) -> Vec<T>
where
    T: serde::de::DeserializeOwned,
{
    let options = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| descriptor.key == key)
        .filter_map(|descriptor| match descriptor.kind {
            SettingKind::Choice { options } => Some(options),
            _ => None,
        })
        .flatten()
        .collect::<Vec<_>>();
    assert!(!options.is_empty(), "{key} has no options");
    options
        .into_iter()
        .map(|option| {
            let parsed = serde_json::from_value(serde_json::Value::String((*option).to_owned()));
            assert!(parsed.is_ok(), "{option} is not a variant of {key}");
            parsed.expect("parsed above")
        })
        .collect()
}

fn appearance(theme: AppearanceTheme, accent: AppearanceAccent) -> AppearanceSettings {
    AppearanceSettings { theme, accent, ..AppearanceSettings::default() }
}

#[test]
fn every_theme_and_accent_resolves() {
    let themes = variants::<AppearanceTheme>(THEME_KEY);
    let accents = variants::<AppearanceAccent>(ACCENT_KEY);
    let mut accent_colors = Vec::new();
    for accent in &accents {
        let dark = resolve(&appearance(AppearanceTheme::Dark, *accent), true);
        accent_colors.push(dark.accent);
        for theme in &themes {
            let palette = resolve(&appearance(*theme, *accent), true);
            assert_eq!(palette.accent, dark.accent);
        }
    }
    accent_colors.sort_unstable();
    accent_colors.dedup();
    assert_eq!(accent_colors.len(), accents.len());
    let dark = resolve(&appearance(AppearanceTheme::Dark, AppearanceAccent::Violet), true);
    let light = resolve(&appearance(AppearanceTheme::Light, AppearanceAccent::Violet), true);
    assert_ne!(dark.background, light.background);
    assert_ne!(dark.text, light.text);
}

#[test]
fn system_theme_follows_the_operating_system() {
    let system = appearance(AppearanceTheme::System, AppearanceAccent::Violet);
    assert_eq!(
        resolve(&system, true),
        resolve(&appearance(AppearanceTheme::Dark, AppearanceAccent::Violet), true)
    );
    assert_eq!(
        resolve(&system, false),
        resolve(&appearance(AppearanceTheme::Light, AppearanceAccent::Violet), false)
    );
}

#[test]
fn density_font_size_and_scale_reach_the_palette() {
    let defaults = resolve(&AppearanceSettings::default(), true);
    let changed = AppearanceSettings {
        density: SurfaceDensity::Spacious,
        font_size_px: 16,
        scale_percent: 150,
        ..AppearanceSettings::default()
    };
    let palette = resolve(&changed, true);
    assert!(palette.row_padding_y_px > defaults.row_padding_y_px);
    assert!(palette.font_size_px > defaults.font_size_px);
    assert!(palette.rem_size_px > defaults.rem_size_px);
}

#[test]
fn an_invalid_binding_yields_a_typed_validation_error() {
    let invalid = KeyboardSettings {
        bindings: [(OPEN_SHORTCUTS_ID.to_owned(), "Hyper+KeyK".to_owned())].into_iter().collect(),
    };
    let rejected = ShortcutRegistry::with_overrides(Platform::Other, &invalid);
    assert!(matches!(rejected, Err(Error::Validation { .. })));
}
