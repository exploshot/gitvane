use gitvane_gpui::atoms::{BadgeTone, SurfaceStyle, SurfaceVariant, surface_style};
use gitvane_gpui::shortcuts::{OPEN_SHORTCUTS_ID, Platform, ShortcutRegistry};
use gitvane_gpui::theme::{apply, resolve};
use gpui::TestAppContext;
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
            let parsed = serde_json::from_value(serde_json::Value::String(option.value.to_owned()));
            assert!(parsed.is_ok(), "{} is not a variant of {key}", option.value);
            parsed.expect("parsed above")
        })
        .collect()
}

fn appearance(theme: AppearanceTheme, accent: AppearanceAccent) -> AppearanceSettings {
    AppearanceSettings { theme, accent, ..AppearanceSettings::default() }
}

#[test]
fn every_theme_and_accent_resolves() {
    let accents = variants::<AppearanceAccent>(ACCENT_KEY);
    let mut accent_colors = Vec::new();
    for accent in &accents {
        let dark = resolve(&appearance(AppearanceTheme::Dark, *accent), true);
        accent_colors.push(dark.accent);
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
fn density_sets_the_status_bar_horizontal_padding() {
    let widths: Vec<f32> =
        [SurfaceDensity::Compact, SurfaceDensity::Comfortable, SurfaceDensity::Spacious]
            .into_iter()
            .map(|density| {
                resolve(&AppearanceSettings { density, ..AppearanceSettings::default() }, true)
                    .status_bar_padding_x_px
            })
            .collect();
    assert_eq!(widths.len(), 3);
    assert_eq!(widths, vec![7.0, 14.0, 22.0]);
}

#[test]
fn an_invalid_binding_yields_a_typed_validation_error() {
    let invalid = KeyboardSettings {
        bindings: [(OPEN_SHORTCUTS_ID.to_owned(), "Hyper+KeyK".to_owned())].into_iter().collect(),
    };
    let rejected = ShortcutRegistry::with_overrides(Platform::Other, &invalid);
    assert!(matches!(rejected, Err(Error::Validation { .. })));
}

const ALPHA_MASK: u32 = 0xff;
const OPAQUE: u32 = 0xff;

#[test]
fn alpha_tints_composite_over_the_diff_surface() {
    let dark = resolve(&appearance(AppearanceTheme::Dark, AppearanceAccent::Violet), true);
    for tint in [dark.diff_addition_bg, dark.diff_deletion_bg, dark.diff_hunk_bg] {
        assert!(tint.bits() & ALPHA_MASK > 0 && tint.bits() & ALPHA_MASK < OPAQUE);
        let blended = gitvane_gpui::theme::composite(dark.diff_surface, tint);
        assert_ne!(blended, dark.diff_surface);
    }
    let opaque_red = gitvane_gpui::theme::tint(0xff0000, 100);
    assert_eq!(gitvane_gpui::theme::composite(dark.diff_surface, opaque_red), 0xff0000);
}

const ISLAND_GAP_PX: f32 = 10.0;
const ISLAND_RADIUS_PX: f32 = 10.0;
const SURFACE_RADIUS_PX: f32 = 6.0;
const MENU_PADDING_PX: f32 = 4.0;
const ISLAND_COLOURS: [(AppearanceTheme, u32, u32); 2] =
    [(AppearanceTheme::Dark, 0x232733, 0x12141bf0), (AppearanceTheme::Light, 0xd6d9e0, 0xfffffff0)];
const SURFACE_TOKENS: [(AppearanceTheme, [SurfaceStyle; 3]); 2] = [
    (
        AppearanceTheme::Dark,
        [
            SurfaceStyle {
                radius_px: SURFACE_RADIUS_PX,
                border: 0x1a1e27,
                background: 0x12141bff,
                padding_px: 0.0,
            },
            SurfaceStyle {
                radius_px: ISLAND_RADIUS_PX,
                border: 0x232733,
                background: 0x12141bf0,
                padding_px: 0.0,
            },
            SurfaceStyle {
                radius_px: SURFACE_RADIUS_PX,
                border: 0x232733,
                background: 0x12141bff,
                padding_px: MENU_PADDING_PX,
            },
        ],
    ),
    (
        AppearanceTheme::Light,
        [
            SurfaceStyle {
                radius_px: SURFACE_RADIUS_PX,
                border: 0xe3e5ea,
                background: 0xffffffff,
                padding_px: 0.0,
            },
            SurfaceStyle {
                radius_px: ISLAND_RADIUS_PX,
                border: 0xd6d9e0,
                background: 0xfffffff0,
                padding_px: 0.0,
            },
            SurfaceStyle {
                radius_px: SURFACE_RADIUS_PX,
                border: 0xd6d9e0,
                background: 0xffffffff,
                padding_px: MENU_PADDING_PX,
            },
        ],
    ),
];

fn concrete_themes() -> Vec<AppearanceTheme> {
    variants::<AppearanceTheme>(THEME_KEY)
        .into_iter()
        .filter(|theme| !matches!(theme, AppearanceTheme::System))
        .collect()
}

#[test]
fn island_tokens_match_the_vue_values_in_both_themes() {
    assert_eq!(ISLAND_COLOURS.len(), concrete_themes().len());
    for (theme, border, background) in ISLAND_COLOURS {
        let palette = resolve(&appearance(theme, AppearanceAccent::Violet), true);
        assert_eq!(palette.island_border, border);
        assert_eq!(palette.island_background.bits(), background);
    }
    assert_eq!(gitvane_gpui::theme::ISLAND_GAP_PX, ISLAND_GAP_PX);
    assert_eq!(gitvane_gpui::theme::ISLAND_RADIUS_PX, ISLAND_RADIUS_PX);
}

#[test]
fn surface_variants_carry_distinct_tokens() {
    assert_eq!(SURFACE_TOKENS.len(), concrete_themes().len());
    let cx = TestAppContext::single();
    for (theme, expected) in SURFACE_TOKENS {
        cx.update(|cx| apply(&appearance(theme, AppearanceAccent::Violet), cx));
        let actual = [SurfaceVariant::Standard, SurfaceVariant::Island, SurfaceVariant::Menu]
            .map(surface_style);
        assert_eq!(actual, expected);
    }
}

#[test]
fn status_pill_tones_have_distinct_text_colours_in_both_themes() {
    for theme_kind in [AppearanceTheme::Dark, AppearanceTheme::Light] {
        let cx = TestAppContext::single();
        cx.update(|cx| apply(&appearance(theme_kind, AppearanceAccent::Violet), cx));
        let palette = gitvane_gpui::theme::palette();
        let expected = [
            (BadgeTone::Neutral, palette.text_secondary),
            (BadgeTone::Accent, palette.accent),
            (BadgeTone::Success, palette.success),
            (BadgeTone::Warning, palette.warning),
            (BadgeTone::Danger, palette.danger),
            (BadgeTone::Info, palette.blue),
        ];
        let mut checked = 0;
        let mut colours = std::collections::BTreeSet::new();
        for (tone, want) in expected {
            assert_eq!(tone.color(), want);
            colours.insert(tone.color());
            checked += 1;
        }
        assert!(checked > 1);
        assert_eq!(colours.len(), checked);
    }
}
