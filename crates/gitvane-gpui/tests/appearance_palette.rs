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

const VUE_DARK_BACKGROUND: u32 = 0x0b0d12;
const VUE_DARK_RAISED: u32 = 0x1c2029;
const VUE_DARK_BORDER: u32 = 0x232733;
const VUE_DARK_MUTED: u32 = 0x8b95a5;
const VUE_DARK_ACCENT: u32 = 0xa99aff;
const VUE_LIGHT_SEMANTICS: [u32; 3] = [0x218739, 0xc9362b, 0x9c6900];
const VUE_ACCENTS: [(AppearanceAccent, u32, u32); 5] = [
    (AppearanceAccent::Violet, 0xa99aff, 0x6554d9),
    (AppearanceAccent::Blue, 0x7cadff, 0x2367c9),
    (AppearanceAccent::Teal, 0x4dd8c7, 0x0b705c),
    (AppearanceAccent::Rose, 0xf38aaa, 0xa92f67),
    (AppearanceAccent::Amber, 0xe5b84c, 0x815000),
];
const ALPHA_MASK: u32 = 0xff;
const OPAQUE: u32 = 0xff;

#[test]
fn dark_palette_matches_the_vue_tokens() {
    let dark = resolve(&appearance(AppearanceTheme::Dark, AppearanceAccent::Violet), true);
    assert_eq!(dark.background, VUE_DARK_BACKGROUND);
    assert_eq!(dark.surface_raised, VUE_DARK_RAISED);
    assert_eq!(dark.border, VUE_DARK_BORDER);
    assert_eq!(dark.text_muted, VUE_DARK_MUTED);
    assert_eq!(dark.accent, VUE_DARK_ACCENT);
    assert!(dark.is_dark);
}

#[test]
fn accent_options_match_the_vue_palette_per_theme() {
    let accents = variants::<AppearanceAccent>(ACCENT_KEY);
    assert_eq!(accents.len(), VUE_ACCENTS.len());
    for (accent, expected_dark, expected_light) in VUE_ACCENTS {
        let dark = resolve(&appearance(AppearanceTheme::Dark, accent), true);
        let light = resolve(&appearance(AppearanceTheme::Light, accent), true);
        assert_eq!(dark.accent, expected_dark);
        assert_eq!(light.accent, expected_light);
        assert_ne!(dark.accent_bg.bits() & ALPHA_MASK, OPAQUE);
        assert_ne!(dark.accent_bg, light.accent_bg);
    }
}

#[test]
fn light_palette_matches_the_vue_tokens() {
    let light = resolve(&appearance(AppearanceTheme::Light, AppearanceAccent::Violet), true);
    assert!(!light.is_dark);
    assert_eq!(
        [
            light.branch_current.bits(),
            light.accent_bg.bits(),
            light.ref_accent.bits(),
            light.ref_accent_edge.bits(),
            light.ref_green.bits(),
            light.ref_green_edge.bits(),
            light.ref_teal.bits(),
            light.ref_teal_edge.bits(),
            light.ref_blue.bits(),
            light.ref_blue_edge.bits(),
            light.ref_pink.bits(),
            light.ref_pink_edge.bits(),
            light.ref_amber.bits(),
            light.ref_amber_edge.bits(),
            light.diff_addition_bg.bits(),
            light.diff_deletion_bg.bits(),
            light.diff_hunk_bg.bits(),
            light.diff_addition_text,
            light.diff_deletion_text,
            light.diff_hunk_text,
        ],
        [
            0x087f730f, 0x5942bd1a, 0x6554d929, 0x6554d959, 0x2187391f, 0x21873947, 0x087f731f,
            0x087f734d, 0x2367c91a, 0x2367c94d, 0xc13e831a, 0xc13e834d, 0x9c69001a, 0x9c690047,
            0x21873917, 0xc9362b17, 0x2367c90f, 0x28763a, 0xa93630, 0x316db8,
        ]
    );
}

#[test]
fn semantic_colours_follow_the_theme() {
    let dark = resolve(&appearance(AppearanceTheme::Dark, AppearanceAccent::Violet), true);
    let light = resolve(&appearance(AppearanceTheme::Light, AppearanceAccent::Violet), true);
    assert_eq!([light.success, light.danger, light.warning], VUE_LIGHT_SEMANTICS);
    for (dark_color, light_color) in [
        (dark.success, light.success),
        (dark.danger, light.danger),
        (dark.warning, light.warning),
        (dark.blue, light.blue),
        (dark.teal, light.teal),
        (dark.pink, light.pink),
        (dark.diff_surface, light.diff_surface),
        (dark.ref_green.bits(), light.ref_green.bits()),
        (dark.ref_amber_edge.bits(), light.ref_amber_edge.bits()),
    ] {
        assert_ne!(dark_color, light_color);
    }
}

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
const ISLAND_SHADOW_OFFSET_Y_PX: f32 = 2.0;
const ISLAND_SHADOW_BLUR_PX: f32 = 8.0;
const ISLAND_SHADOW_ALPHA: f32 = 24.0 / 255.0;
const ALPHA_TOLERANCE: f32 = 0.001;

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
    let shadow = gitvane_gpui::theme::island_shadow();
    assert_eq!(shadow.offset.y, gpui::px(ISLAND_SHADOW_OFFSET_Y_PX));
    assert_eq!(shadow.offset.x, gpui::px(0.0));
    assert_eq!(shadow.blur_radius, gpui::px(ISLAND_SHADOW_BLUR_PX));
    assert!((shadow.color.a - ISLAND_SHADOW_ALPHA).abs() < ALPHA_TOLERANCE);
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
