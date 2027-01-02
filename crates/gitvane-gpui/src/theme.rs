use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};

use crate::model::{SyntaxKind, SyntaxLanguage};
use gpui::{App, BoxShadow, FontFeatures, Rgba, Styled, WindowAppearance, point, px, rgb, rgba};
use shared_types::durable::{
    AppearanceAccent, AppearanceSettings, AppearanceTheme, DEFAULT_UI_FONT_SIZE_PX,
    GraphHoverLineage, SYNTAX_COLOR_KEY_SEPARATOR, SYNTAX_COLOR_PREFIX, SurfaceDensity,
    SyntaxScheme, parse_syntax_color,
};

const BASE_REM_PX: f32 = 16.0;
const PERCENT: u32 = 100;
const ROW_PADDING_COMPACT_PX: f32 = 8.0;
const ROW_PADDING_COMFORTABLE_PX: f32 = 12.0;
const ROW_PADDING_SPACIOUS_PX: f32 = 16.0;
const STATUS_BAR_PADDING_X_COMPACT_PX: f32 = 7.0;
const STATUS_BAR_PADDING_X_COMFORTABLE_PX: f32 = 14.0;
const STATUS_BAR_PADDING_X_SPACIOUS_PX: f32 = 22.0;

const ALPHA_MAX: u32 = 255;
const ALPHA_ROUNDING: u32 = 50;
const CHANNEL_ROUNDING: u32 = ALPHA_MAX / 2;
const RGB_CHANNELS: u32 = 3;
const BYTE_BITS: u32 = 8;
const BYTE_MASK: u32 = 0xff;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tint(u32);

impl Tint {
    pub const fn bits(self) -> u32 {
        self.0
    }

    pub fn rgba(self) -> Rgba {
        rgba(self.0)
    }
}

pub fn tabular_figures() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![(TABULAR_FIGURES_TAG.to_owned(), 1)]))
}

pub const fn tint(rgb: u32, percent: u32) -> Tint {
    Tint((rgb << BYTE_BITS) | ((percent * ALPHA_MAX + ALPHA_ROUNDING) / PERCENT))
}

pub const fn solid(rgb: u32) -> u32 {
    tint(rgb, PERCENT).bits()
}

pub fn composite(base: u32, overlay: Tint) -> u32 {
    let alpha = overlay.0 & BYTE_MASK;
    let source = overlay.0 >> BYTE_BITS;
    (0..RGB_CHANNELS).fold(0, |color, channel| {
        let shift = channel * BYTE_BITS;
        let over = (source >> shift) & BYTE_MASK;
        let under = (base >> shift) & BYTE_MASK;
        let mixed = (over * alpha + under * (ALPHA_MAX - alpha) + CHANNEL_ROUNDING) / ALPHA_MAX;
        color | (mixed << shift)
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub is_dark: bool,
    pub background: u32,
    pub surface: u32,
    pub surface_sunken: u32,
    pub surface_raised: u32,
    pub wash_hover: u32,
    pub control_border: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub text_secondary: u32,
    pub text_faint: u32,
    pub on_accent: u32,
    pub panel_background: u32,
    pub panel_border: u32,
    pub island_background: Tint,
    pub island_border: u32,
    pub success: u32,
    pub danger: u32,
    pub warning: u32,
    pub blue: u32,
    pub teal: u32,
    pub pink: u32,
    pub crit: u32,
    pub diff_surface: u32,
    pub diff_gutter: u32,
    pub diff_gutter_addition_bg: Tint,
    pub diff_gutter_deletion_bg: Tint,
    pub diff_addition_bg: Tint,
    pub diff_deletion_bg: Tint,
    pub diff_addition_word_bg: Tint,
    pub diff_deletion_word_bg: Tint,
    pub diff_hunk_bg: Tint,
    pub diff_addition_text: u32,
    pub diff_deletion_text: u32,
    pub diff_hunk_text: u32,
    pub ref_blue: Tint,
    pub ref_blue_edge: Tint,
    pub passed_bg: Tint,
    pub running_bg: Tint,
    pub failed_bg: Tint,
    pub accent: u32,
    pub accent_bg: Tint,
    pub found_bg: Tint,
    pub range_bg: Tint,
    pub ansi_red: u32,
    pub ansi_green: u32,
    pub ansi_yellow: u32,
    pub ansi_blue: u32,
    pub ansi_magenta: u32,
    pub ansi_cyan: u32,
    pub ansi_white: u32,
    pub ansi_dim: u32,
    pub danger_soft: Tint,
    pub warning_soft: Tint,
    pub row_divider: Tint,
    pub density: SurfaceDensity,
    pub hover_lineage: GraphHoverLineage,
    pub mark_agent_commits: bool,
    pub row_padding_y_px: f32,
    pub status_bar_padding_x_px: f32,
    pub font_size_px: f32,
    pub rem_size_px: f32,
}

#[derive(Debug, Clone, Copy)]
struct AccentTone {
    color: u32,
    background: Tint,
}

const ISLAND_BACKGROUND_PERCENT: u32 = 94;
const PILL_TINT_PERCENT: u32 = 12;
const FOUND_ROW_TINT_PERCENT: u32 = 18;
const ROW_DIVIDER_PERCENT: u32 = 45;
const RANGE_TINT_PERCENT: u32 = 30;
const DARK_ACCENT_BG_PERCENT: u32 = 8;
const LIGHT_ACCENT_BG_PERCENT: u32 = 10;

const LIGHT_FAILED_TINT_PERCENT: u32 = 10;
const LOG_DANGER_SOFT_DARK_PERCENT: u32 = 14;
const LOG_DANGER_SOFT_LIGHT_PERCENT: u32 = 8;
const LOG_WARNING_SOFT_DARK_PERCENT: u32 = 12;
const LOG_WARNING_SOFT_LIGHT_PERCENT: u32 = 10;
const DARK_GREEN: u32 = 0x3fb950;
const DARK_RED: u32 = 0xf85149;
const DARK_ANSI_RED: u32 = 0xff7b72;
const DARK_WARNING_TEXT: u32 = 0xd6a032;
const DARK_BLUE: u32 = 0x4c8dff;
const LIGHT_GREEN: u32 = 0x218739;
const LIGHT_RED: u32 = 0xc9362b;
const LIGHT_BLUE: u32 = 0x2367c9;
const LIGHT_AMBER: u32 = 0x9c6900;
const LIGHT_SUCCESS_TEXT: u32 = 0x1a7030;
const LIGHT_DANGER_TEXT: u32 = 0xb3261e;
const LIGHT_WARNING_TEXT: u32 = 0x7d5600;

const DARK_VIOLET: AccentTone = accent_tone(AppearanceAccent::Violet, true);
const LIGHT_VIOLET: AccentTone = accent_tone(AppearanceAccent::Violet, false);

const DARK: Palette = Palette {
    is_dark: true,
    background: 0x0b0d12,
    surface: 0x1a1d26,
    surface_sunken: 0x08090d,
    surface_raised: 0x1a1d26,
    wash_hover: 0x1d1f26,
    control_border: 0x5b6272,
    border: 0x232733,
    text: 0xe6e8ee,
    text_muted: 0x98a1b1,
    text_secondary: 0x98a1b1,
    text_faint: 0x8b95a5,
    on_accent: 0x0b0d12,
    panel_background: 0x12141b,
    panel_border: 0x1a1e27,
    island_background: tint(0x12141b, ISLAND_BACKGROUND_PERCENT),
    island_border: 0x232733,
    success: DARK_GREEN,
    danger: DARK_RED,
    warning: DARK_WARNING_TEXT,
    blue: DARK_BLUE,
    teal: 0x2dd4bf,
    pink: 0xf472b6,
    crit: 0xff5c8a,
    diff_surface: 0x0c0e14,
    diff_gutter: 0x07090d,
    diff_gutter_addition_bg: tint(DARK_GREEN, 32),
    diff_gutter_deletion_bg: tint(DARK_RED, 32),
    diff_addition_bg: tint(DARK_GREEN, 18),
    diff_deletion_bg: tint(DARK_RED, 18),
    diff_addition_word_bg: tint(DARK_GREEN, 45),
    diff_deletion_word_bg: tint(DARK_RED, 45),
    diff_hunk_bg: tint(DARK_BLUE, 6),
    diff_addition_text: 0x93d7a0,
    diff_deletion_text: 0xf0a7a2,
    diff_hunk_text: 0x5b8bd6,
    ref_blue: tint(DARK_BLUE, 14),
    ref_blue_edge: tint(DARK_BLUE, 35),
    passed_bg: tint(DARK_GREEN, PILL_TINT_PERCENT),
    running_bg: tint(DARK_WARNING_TEXT, PILL_TINT_PERCENT),
    failed_bg: tint(DARK_RED, PILL_TINT_PERCENT),
    accent: DARK_VIOLET.color,
    accent_bg: DARK_VIOLET.background,
    found_bg: tint(DARK_WARNING_TEXT, FOUND_ROW_TINT_PERCENT),
    range_bg: tint(DARK_VIOLET.color, RANGE_TINT_PERCENT),
    ansi_red: DARK_ANSI_RED,
    ansi_green: 0x56d364,
    ansi_yellow: DARK_WARNING_TEXT,
    ansi_blue: 0x79c0ff,
    ansi_magenta: 0xd2a8ff,
    ansi_cyan: 0x56d4dd,
    ansi_white: 0xe6edf3,
    ansi_dim: 0x6b7483,
    danger_soft: tint(DARK_ANSI_RED, LOG_DANGER_SOFT_DARK_PERCENT),
    warning_soft: tint(DARK_WARNING_TEXT, LOG_WARNING_SOFT_DARK_PERCENT),
    row_divider: tint(0x1a1e27, ROW_DIVIDER_PERCENT),
    density: SurfaceDensity::Comfortable,
    hover_lineage: GraphHoverLineage::Ancestors,
    mark_agent_commits: false,
    row_padding_y_px: ROW_PADDING_COMFORTABLE_PX,
    status_bar_padding_x_px: STATUS_BAR_PADDING_X_COMFORTABLE_PX,
    font_size_px: DEFAULT_UI_FONT_SIZE_PX as f32,
    rem_size_px: BASE_REM_PX,
};

pub fn palette_of(dark: bool) -> Palette {
    if dark { DARK } else { LIGHT }
}

const LIGHT: Palette = Palette {
    is_dark: false,
    background: 0xf5f6f8,
    surface: 0xffffff,
    surface_sunken: 0xf3f4f6,
    surface_raised: 0xffffff,
    wash_hover: 0xf4f4f4,
    control_border: 0x858c99,
    border: 0xd6d9e0,
    text: 0x20232b,
    text_muted: 0x555d6b,
    text_secondary: 0x555d6b,
    text_faint: 0x515966,
    on_accent: 0xffffff,
    panel_background: 0xffffff,
    panel_border: 0xe3e5ea,
    island_background: tint(0xffffff, ISLAND_BACKGROUND_PERCENT),
    island_border: 0xd6d9e0,
    success: LIGHT_SUCCESS_TEXT,
    danger: LIGHT_DANGER_TEXT,
    warning: LIGHT_WARNING_TEXT,
    blue: LIGHT_BLUE,
    teal: 0x087f73,
    pink: 0xc13e83,
    crit: 0xb0124a,
    diff_surface: 0xffffff,
    diff_gutter: 0xf1f2f4,
    diff_gutter_addition_bg: tint(LIGHT_GREEN, 28),
    diff_gutter_deletion_bg: tint(LIGHT_RED, 28),
    diff_addition_bg: tint(LIGHT_GREEN, 15),
    diff_deletion_bg: tint(LIGHT_RED, 15),
    diff_addition_word_bg: tint(LIGHT_GREEN, 38),
    diff_deletion_word_bg: tint(LIGHT_RED, 38),
    diff_hunk_bg: tint(LIGHT_BLUE, 6),
    diff_addition_text: 0x28763a,
    diff_deletion_text: 0xa93630,
    diff_hunk_text: 0x316db8,
    ref_blue: tint(LIGHT_BLUE, 10),
    ref_blue_edge: tint(LIGHT_BLUE, 30),
    passed_bg: tint(LIGHT_GREEN, PILL_TINT_PERCENT),
    running_bg: tint(LIGHT_AMBER, PILL_TINT_PERCENT),
    failed_bg: tint(LIGHT_RED, LIGHT_FAILED_TINT_PERCENT),
    accent: LIGHT_VIOLET.color,
    accent_bg: LIGHT_VIOLET.background,
    found_bg: tint(LIGHT_WARNING_TEXT, FOUND_ROW_TINT_PERCENT),
    range_bg: tint(LIGHT_VIOLET.color, RANGE_TINT_PERCENT),
    ansi_red: LIGHT_DANGER_TEXT,
    ansi_green: LIGHT_SUCCESS_TEXT,
    ansi_yellow: LIGHT_WARNING_TEXT,
    ansi_blue: 0x1f5fbf,
    ansi_magenta: 0x8250df,
    ansi_cyan: 0x0a7a7a,
    ansi_white: 0x4a5160,
    ansi_dim: 0x6b7483,
    danger_soft: tint(LIGHT_DANGER_TEXT, LOG_DANGER_SOFT_LIGHT_PERCENT),
    warning_soft: tint(LIGHT_WARNING_TEXT, LOG_WARNING_SOFT_LIGHT_PERCENT),
    row_divider: tint(0xe3e5ea, ROW_DIVIDER_PERCENT),
    ..DARK
};

const fn accent_tone(accent: AppearanceAccent, dark: bool) -> AccentTone {
    let percent = if dark { DARK_ACCENT_BG_PERCENT } else { LIGHT_ACCENT_BG_PERCENT };
    let (color, background) = match (accent, dark) {
        (AppearanceAccent::Violet, true) => (0xa99aff, 0xad9cff),
        (AppearanceAccent::Blue, true) => (0x7cadff, 0x80b8ff),
        (AppearanceAccent::Teal, true) => (0x4dd8c7, 0x67d5bd),
        (AppearanceAccent::Rose, true) => (0xf38aaa, 0xffa3bc),
        (AppearanceAccent::Amber, true) => (0xe5b84c, 0xecc56d),
        (AppearanceAccent::Violet, false) => (0x6554d9, 0x5942bd),
        (AppearanceAccent::Blue, false) => (LIGHT_BLUE, 0x1259ae),
        (AppearanceAccent::Teal, false) => (0x0b705c, 0x0b705c),
        (AppearanceAccent::Rose, false) => (0xa92f67, 0xaa355c),
        (AppearanceAccent::Amber, false) => (0x815000, 0x815000),
    };
    AccentTone { color, background: tint(background, percent) }
}

const ACCENTS: [AppearanceAccent; 5] = [
    AppearanceAccent::Violet,
    AppearanceAccent::Blue,
    AppearanceAccent::Teal,
    AppearanceAccent::Rose,
    AppearanceAccent::Amber,
];

fn accent_name(accent: AppearanceAccent) -> &'static str {
    match accent {
        AppearanceAccent::Violet => "violet",
        AppearanceAccent::Blue => "blue",
        AppearanceAccent::Teal => "teal",
        AppearanceAccent::Rose => "rose",
        AppearanceAccent::Amber => "amber",
    }
}

pub fn accent_named(option: &str) -> Option<AppearanceAccent> {
    ACCENTS.into_iter().find(|accent| accent_name(*accent) == option)
}

pub fn accent_swatch(option: &str) -> Option<u32> {
    let dark = palette().is_dark;
    accent_named(option).map(|accent| accent_tone(accent, dark).color)
}

fn with_accent(base: Palette, accent: AppearanceAccent) -> Palette {
    let tone = accent_tone(accent, base.is_dark);
    Palette {
        accent: tone.color,
        accent_bg: tone.background,
        range_bg: tint(tone.color, RANGE_TINT_PERCENT),
        ..base
    }
}

fn row_padding(density: SurfaceDensity) -> f32 {
    match density {
        SurfaceDensity::Compact => ROW_PADDING_COMPACT_PX,
        SurfaceDensity::Comfortable => ROW_PADDING_COMFORTABLE_PX,
        SurfaceDensity::Spacious => ROW_PADDING_SPACIOUS_PX,
    }
}

fn status_bar_padding(density: SurfaceDensity) -> f32 {
    match density {
        SurfaceDensity::Compact => STATUS_BAR_PADDING_X_COMPACT_PX,
        SurfaceDensity::Comfortable => STATUS_BAR_PADDING_X_COMFORTABLE_PX,
        SurfaceDensity::Spacious => STATUS_BAR_PADDING_X_SPACIOUS_PX,
    }
}

pub fn resolve(appearance: &AppearanceSettings, system_dark: bool) -> Palette {
    let base = match appearance.theme {
        AppearanceTheme::Dark => DARK,
        AppearanceTheme::Light => LIGHT,
        AppearanceTheme::System if system_dark => DARK,
        AppearanceTheme::System => LIGHT,
    };
    Palette {
        density: appearance.density,
        hover_lineage: appearance.graph_hover_lineage,
        mark_agent_commits: appearance.mark_agent_commits,
        row_padding_y_px: row_padding(appearance.density),
        status_bar_padding_x_px: status_bar_padding(appearance.density),
        font_size_px: f32::from(appearance.font_size_px),
        rem_size_px: BASE_REM_PX * f32::from(appearance.scale_percent) / PERCENT as f32,
        ..with_accent(base, appearance.accent)
    }
}

thread_local! {
    static CURRENT: Cell<Palette> = const { Cell::new(DARK) };
    static COMMITTED: Cell<Palette> = const { Cell::new(DARK) };
}

pub fn palette() -> Palette {
    CURRENT.with(Cell::get)
}

pub fn sized(standard_px: f32) -> f32 {
    standard_px * (palette().font_size_px / f32::from(DEFAULT_UI_FONT_SIZE_PX))
}

#[derive(Clone, Copy)]
struct SyntaxTone {
    dark: u32,
    light: u32,
}

const fn tone(dark: u32, light: u32) -> SyntaxTone {
    SyntaxTone { dark, light }
}

const SYNTAX_TYPE_TONE: SyntaxTone = tone(0x4ec9b0, 0x267f99);

const SYNTAX_OVERRIDES: [(SyntaxLanguage, SyntaxKind, SyntaxTone); 5] = [
    ("csharp", SyntaxKind::Attribute, SYNTAX_TYPE_TONE),
    ("html", SyntaxKind::Attribute, tone(0x9cdcfe, 0xe50000)),
    ("yaml", SyntaxKind::Property, tone(0x569cd6, 0x0451a5)),
    ("toml", SyntaxKind::Property, tone(0x569cd6, 0x0451a5)),
    ("markdown", SyntaxKind::Keyword, tone(0x4fc1ff, 0x0451a5)),
];

fn scheme_tone(scheme: SyntaxScheme, kind: SyntaxKind) -> SyntaxTone {
    match (scheme, kind) {
        (SyntaxScheme::Classic, SyntaxKind::Keyword) => tone(0x569cd6, 0x0000ff),
        (SyntaxScheme::Classic, SyntaxKind::String) => tone(0xce9178, 0xa31515),
        (SyntaxScheme::Classic, SyntaxKind::Number) => tone(0xb5cea8, 0x098658),
        (SyntaxScheme::Classic, SyntaxKind::Comment) => tone(0x7ca668, 0x4d7a2e),
        (SyntaxScheme::Classic, SyntaxKind::Type) => SYNTAX_TYPE_TONE,
        (SyntaxScheme::Classic, SyntaxKind::Interface) => tone(0xb8d7a3, 0x007a62),
        (SyntaxScheme::Classic, SyntaxKind::Function) => tone(0xdcdcaa, 0x795e26),
        (SyntaxScheme::Classic, SyntaxKind::Property) => tone(0x9cdcfe, 0x001080),
        (SyntaxScheme::Classic, SyntaxKind::Attribute) => tone(0xd7ba7d, 0x7a3e9d),
        (SyntaxScheme::Classic, SyntaxKind::Tag) => tone(0x569cd6, 0x800000),
        (SyntaxScheme::Classic, SyntaxKind::Constant) => tone(0x4fc1ff, 0x0070c1),
        (SyntaxScheme::Classic, SyntaxKind::Macro) => tone(0xc586c0, 0xaf00db),
        (SyntaxScheme::Classic, SyntaxKind::Label) => tone(0xd7ba7d, 0x946200),
        (SyntaxScheme::Vivid, SyntaxKind::Keyword) => tone(0xff7b72, 0xcf222e),
        (SyntaxScheme::Vivid, SyntaxKind::String) => tone(0xa5d6ff, 0x0a3069),
        (SyntaxScheme::Vivid, SyntaxKind::Number) => tone(0xf2cc60, 0x7d4e00),
        (SyntaxScheme::Vivid, SyntaxKind::Comment) => tone(0x8b949e, 0x6e7781),
        (SyntaxScheme::Vivid, SyntaxKind::Type) => tone(0xffa657, 0x953800),
        (SyntaxScheme::Vivid, SyntaxKind::Interface) => tone(0x3fb950, 0x1a7f37),
        (SyntaxScheme::Vivid, SyntaxKind::Function) => tone(0xd2a8ff, 0x8250df),
        (SyntaxScheme::Vivid, SyntaxKind::Property) => tone(0x56d4dd, 0x1b7c83),
        (SyntaxScheme::Vivid, SyntaxKind::Attribute) => tone(0xe3b341, 0x9a6700),
        (SyntaxScheme::Vivid, SyntaxKind::Tag) => tone(0x7ee787, 0x116329),
        (SyntaxScheme::Vivid, SyntaxKind::Constant) => tone(0x58a6ff, 0x0969da),
        (SyntaxScheme::Vivid, SyntaxKind::Macro) => tone(0xf778ba, 0xbf3989),
        (SyntaxScheme::Vivid, SyntaxKind::Label) => tone(0xe3b341, 0x9a6700),
        (SyntaxScheme::Muted, SyntaxKind::Keyword) => tone(0x9aa84a, 0x6c7a00),
        (SyntaxScheme::Muted, SyntaxKind::String) => tone(0x2aa198, 0x1f7f78),
        (SyntaxScheme::Muted, SyntaxKind::Number) => tone(0xe0699f, 0xb72a6f),
        (SyntaxScheme::Muted, SyntaxKind::Comment) => tone(0x7c8b8f, 0x8a9a9a),
        (SyntaxScheme::Muted, SyntaxKind::Type) => tone(0xd9a520, 0x8f6c00),
        (SyntaxScheme::Muted, SyntaxKind::Interface) => tone(0xcb8f3c, 0x9a6a1f),
        (SyntaxScheme::Muted, SyntaxKind::Function) => tone(0x4aa3e8, 0x1f6fb0),
        (SyntaxScheme::Muted, SyntaxKind::Property) => tone(0x6c9ec8, 0x4a7ba6),
        (SyntaxScheme::Muted, SyntaxKind::Attribute) => tone(0xe07048, 0xb03a0e),
        (SyntaxScheme::Muted, SyntaxKind::Tag) => tone(0xdc6b5a, 0xb5473a),
        (SyntaxScheme::Muted, SyntaxKind::Constant) => tone(0x8a8fe0, 0x5459a8),
        (SyntaxScheme::Muted, SyntaxKind::Macro) => tone(0xb07ac9, 0x8d4fa8),
        (SyntaxScheme::Muted, SyntaxKind::Label) => tone(0xd9a520, 0x8f6c00),
    }
}

pub const SYNTAX_PRESET_COLORS: [u32; 8] =
    [0xff7b72, 0xf2cc60, 0x7ee787, 0x56d4dd, 0x58a6ff, 0xd2a8ff, 0xf778ba, 0xc9d1d9];

pub const SYNTAX_HEX_FIELD_PX: f32 = 96.0;
pub const DEFAULT_SYNTAX_LANGUAGE: SyntaxLanguage = "typescript";

pub fn syntax_color_key(language: SyntaxLanguage, kind: SyntaxKind) -> String {
    format!("{language}{SYNTAX_COLOR_KEY_SEPARATOR}{}", kind.key())
}

pub fn syntax_color_hex(color: u32) -> String {
    format!("{SYNTAX_COLOR_PREFIX}{color:06x}")
}

#[derive(Default)]
struct SyntaxStyle {
    scheme: SyntaxScheme,
    overrides: HashMap<String, HashMap<SyntaxKind, u32>>,
    revision: u64,
}

thread_local! {
    static SYNTAX_STYLE: RefCell<SyntaxStyle> = RefCell::new(SyntaxStyle::default());
}

fn parsed_overrides(
    colors: &BTreeMap<String, String>,
) -> HashMap<String, HashMap<SyntaxKind, u32>> {
    let mut overrides: HashMap<String, HashMap<SyntaxKind, u32>> = HashMap::new();
    for (key, color) in colors {
        let parsed = key.split_once(SYNTAX_COLOR_KEY_SEPARATOR).and_then(|(language, kind)| {
            let kind = SyntaxKind::ALL.into_iter().find(|candidate| candidate.key() == kind)?;
            Some((language, kind, parse_syntax_color(color)?))
        });
        if let Some((language, kind, color)) = parsed {
            overrides.entry(language.to_owned()).or_default().insert(kind, color);
        }
    }
    overrides
}

fn set_syntax_style(appearance: &AppearanceSettings) {
    let overrides = parsed_overrides(&appearance.syntax_colors);
    SYNTAX_STYLE.with_borrow_mut(|style| {
        if style.scheme != appearance.syntax_scheme || style.overrides != overrides {
            style.scheme = appearance.syntax_scheme;
            style.overrides = overrides;
            style.revision += 1;
        }
    });
}

pub fn syntax_revision() -> u64 {
    SYNTAX_STYLE.with_borrow(|style| style.revision)
}

pub fn syntax_color(dark: bool, language: Option<SyntaxLanguage>, kind: SyntaxKind) -> u32 {
    let (scheme, overridden) = SYNTAX_STYLE.with_borrow(|style| {
        let color = language.and_then(|language| style.overrides.get(language)?.get(&kind));
        (style.scheme, color.copied())
    });
    if let Some(color) = overridden {
        return color;
    }
    let classic = scheme == SyntaxScheme::Classic;
    let tone = SYNTAX_OVERRIDES
        .iter()
        .find(|entry| classic && Some(entry.0) == language && entry.1 == kind)
        .map_or_else(|| scheme_tone(scheme, kind), |entry| entry.2);
    if dark { tone.dark } else { tone.light }
}

pub fn query_invalid_color() -> u32 {
    palette().danger
}

pub fn apply(appearance: &AppearanceSettings, cx: &mut App) {
    let system_dark =
        matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    let resolved = resolve(appearance, system_dark);
    CURRENT.with(|current| current.set(resolved));
    COMMITTED.with(|committed| committed.set(resolved));
    set_syntax_style(appearance);
    crate::theme_bridge::sync(&resolved, cx);
    cx.refresh_windows();
}

pub fn revert_preview(cx: &mut App) {
    let committed = COMMITTED.with(Cell::get);
    CURRENT.with(|current| current.set(committed));
    crate::theme_bridge::sync(&committed, cx);
    cx.refresh_windows();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceDraft {
    FontSize(u8),
    ScalePercent(u16),
    Accent(AppearanceAccent),
}

pub fn preview(draft: AppearanceDraft, cx: &mut App) {
    let previewed = CURRENT.with(|current| {
        let shown = current.get();
        let next = match draft {
            AppearanceDraft::FontSize(px) => Palette { font_size_px: f32::from(px), ..shown },
            AppearanceDraft::ScalePercent(percent) => {
                Palette { rem_size_px: BASE_REM_PX * f32::from(percent) / PERCENT as f32, ..shown }
            }
            AppearanceDraft::Accent(accent) => with_accent(shown, accent),
        };
        current.set(next);
        next
    });
    crate::theme_bridge::sync(&previewed, cx);
    cx.refresh_windows();
}

pub const SPACE_4_PX: f32 = 4.0;
pub const SPACE_8_PX: f32 = 8.0;
pub const SPACE_12_PX: f32 = 12.0;
pub const RADIUS_SM_PX: f32 = 4.0;
pub const RADIUS_MD_PX: f32 = 6.0;
pub const RADIUS_XL_PX: f32 = 8.0;
pub const RADIUS_LG_PX: f32 = 10.0;
pub const RADIUS_FULL_PX: f32 = 999.0;
pub const CONTROL_H_SM_PX: f32 = 24.0;
pub const CONTROL_H_PX: f32 = 28.0;
pub const CONTROL_H_LG_PX: f32 = 32.0;
pub const ICON_SM_PX: f32 = 12.0;
pub const ICON_MD_PX: f32 = 14.0;
pub const ICON_LG_PX: f32 = 16.0;
pub const ICON_XL_PX: f32 = 20.0;
pub const ICON_EMPTY_PX: f32 = 32.0;
pub const BUTTON_H_PX: f32 = 30.0;
pub const BUTTON_TEXT_PX: f32 = 12.5;
pub const TYPE_PAGE_TITLE_PX: f32 = 20.0;
pub const TYPE_PANE_TITLE_PX: f32 = 17.0;
pub const TYPE_TITLE_PX: f32 = 14.0;
pub const TYPE_CAPTION_PX: f32 = 11.0;
pub const MARKDOWN_HEADING_PX: f32 = 15.0;
pub const TYPE_ROW_PRIMARY_PX: f32 = 13.0;
pub const TYPE_ROW_SECONDARY_PX: f32 = 12.0;
pub const TYPE_BODY_LINE: f32 = 1.55;
pub const TYPE_STAT_PX: f32 = 24.0;
pub const ROW_H_DENSE_PX: f32 = 24.0;
pub const ROW_H_PX: f32 = 28.0;
pub const ROW_H_THREE_PX: f32 = 56.0;
pub const TABLE_HEADER_H_PX: f32 = 28.0;
pub const CAPTION_H_PX: f32 = 24.0;
pub const PANE_RAIL_PX: f32 = 56.0;
pub const PANE_NAV_DEFAULT_PX: f32 = 220.0;
pub const PANE_NAV_MIN_PX: f32 = 160.0;
pub const PANE_NAV_MAX_PX: f32 = 420.0;
pub const PANE_ASIDE_DEFAULT_PX: f32 = 320.0;
pub const PANE_ASIDE_MIN_PX: f32 = 230.0;
pub const PANE_ASIDE_MAX_PX: f32 = 520.0;
pub const PANE_DETAIL_DEFAULT_PX: f32 = 440.0;
pub const PANE_DETAIL_MIN_PX: f32 = 340.0;
pub const PANE_DETAIL_MAX_PX: f32 = 680.0;
pub const PANE_CENTRE_MIN_PX: f32 = 392.0;
pub const DETAIL_READING_WIDTH_PX: f32 = 800.0;
pub const DETAIL_SIDE_WIDTH_PX: f32 = 340.0;
pub const DETAIL_PAGE_WIDTH_PX: f32 = DETAIL_READING_WIDTH_PX + DETAIL_SIDE_WIDTH_PX + SPACE_16_PX;
pub const DETAIL_STACK_HEIGHT_PX: f32 = 160.0;
pub const DETAIL_SUBTASKS_VISIBLE_ROWS: usize = 8;
pub const DETAIL_PROGRESS_BAR_PX: f32 = 6.0;
pub const DETAIL_STACKED_BELOW_PX: f32 =
    DETAIL_READING_WIDTH_PX + DETAIL_SIDE_WIDTH_PX + SPACE_16_PX * 2.0;
const DASHBOARD_MIN_WIDTH_PX: f32 = PANE_CENTRE_MIN_PX * 2.0 + GRID_GAP_PX + SPACE_16_PX * 2.0;
const REPOSITORY_MIN_WIDTH_PX: f32 = PANE_NAV_MIN_PX + PANE_CENTRE_MIN_PX + PANE_DETAIL_MIN_PX;
pub const WINDOW_MIN_WIDTH_PX: f32 = if DASHBOARD_MIN_WIDTH_PX > REPOSITORY_MIN_WIDTH_PX {
    DASHBOARD_MIN_WIDTH_PX
} else {
    REPOSITORY_MIN_WIDTH_PX
};
pub const WINDOW_MIN_HEIGHT_PX: f32 = PANE_CENTRE_MIN_PX;
pub const REF_NEUTRAL_FILL_PERCENT: u32 = 10;
pub const REF_NEUTRAL_EDGE_PERCENT: u32 = 28;
pub const SPLIT_HIT_PX: f32 = 8.0;
pub const SPLIT_LINE_PX: f32 = 1.0;
pub const SPLIT_LINE_ACTIVE_PX: f32 = 2.0;
pub const PAGE_MAX_FORM_PX: f32 = 760.0;
pub const PANEL_HEADER_H_PX: f32 = 28.0;
pub const TOOLTIP_OPEN_MS: u64 = 300;
pub const TOOLTIP_WARM_MS: u64 = 300;
pub const HOVERCARD_OPEN_MS: u64 = 500;
pub const HOVERCARD_CLOSE_MS: u64 = 300;
pub const HOVERCARD_SAFE_CLOSE_MS: u64 = 700;
pub const HOVERCARD_SAFE_HEIGHT_PX: f32 = 320.0;
pub const HOVERCARD_OFFSET_X_PX: f32 = 12.0;
pub const HOVERCARD_OFFSET_Y_PX: f32 = 16.0;
pub const HOVERCARD_LINE_PX: f32 = 18.0;

pub const TITLEBAR_HEIGHT_PX: f32 = 52.0;
pub const TITLEBAR_INSET_PX: f32 = if cfg!(target_os = "macos") { 72.0 } else { 12.0 };
pub const SPACE_16_PX: f32 = 16.0;
pub const SPACE_10_PX: f32 = 10.0;
pub const SPACE_HAIRLINE_PX: f32 = 2.0;
pub const TAB_LABEL_MIN_WIDTH_PX: f32 = 80.0;
pub const TAB_MIN_WIDTH_PX: f32 = 72.0;
pub const TAB_LABEL_COLLAPSE_WIDTH_PX: f32 = 112.0;
pub const TAB_PILLS_COLLAPSE_WIDTH_PX: f32 = 208.0;
pub const TAB_EDGE_SCROLL_PX: f32 = 28.0;
pub const TAB_EDGE_SCROLL_STEP_PX: f32 = 8.0;
pub const TAB_MAX_WIDTH_PX: f32 = 238.0;
pub const REVEAL_HIDDEN_OPACITY: f32 = 0.0;
pub const REVEAL_VISIBLE_OPACITY: f32 = 1.0;
pub const SPACE_6_PX: f32 = 6.0;
pub const SPLIT_CHEVRON_WIDTH_PX: f32 = 30.0;
pub const TAB_MENU_WIDTH_PX: f32 = 238.0;
pub const TAB_REMOTE_WIDTH_PX: f32 = 280.0;
pub const TAB_REMOTE_STATUS_MAX_WIDTH_PX: f32 = 96.0;
pub const REMOTE_LOCATION_MAX_WIDTH_PX: f32 = 240.0;
pub const WINDOW_CONTROL_WIDTH_PX: f32 = 36.0;
pub const WINDOW_RESIZE_EDGE_PX: f32 = 6.0;
pub const WINDOW_RESIZE_CORNER_PX: f32 = 12.0;
pub const SOURCE_MENU_WIDTH_PX: f32 = 258.0;
pub const ACCOUNT_MENU_WIDTH_PX: f32 = 210.0;
pub const ACCOUNT_AVATAR_PX: f32 = 28.0;
pub const SEARCH_TRIGGER_WIDTH_PX: f32 = 220.0;

pub const SOURCE_DIALOG_WIDTH_PX: f32 = 440.0;
pub const FORGE_DIALOG_WIDTH_PX: f32 = 720.0;
pub const FORGE_DIALOG_HEIGHT_PX: f32 = 680.0;
pub const WELCOME_DIALOG_HEIGHT_PX: f32 = 344.0;
pub const FORGE_LIST_HEIGHT_PX: f32 = 400.0;
pub const FORGE_ROW_STARS_WIDTH_PX: f32 = 72.0;
pub const FORGE_ROW_DATE_WIDTH_PX: f32 = 96.0;
pub const FORGE_ROW_ACTION_WIDTH_PX: f32 = 96.0;
pub const FORGE_DATE_CHARACTERS: usize = 10;
pub const FORGE_SEARCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const SAVED_EDITOR_WIDTH_PX: f32 = 760.0;
pub const SAVED_EDITOR_HEIGHT_PX: f32 = 600.0;
pub const SAVED_PREVIEW_HEIGHT_PX: f32 = 32.0;
pub const SAVED_NAME_BODY_HEIGHT_PX: f32 = 72.0;
pub const SAVED_CLAUSE_MENU_WIDTH_PX: f32 = 220.0;
pub const REMOTE_WORKER_INPUT_MIN_HEIGHT_PX: f32 = 72.0;
pub const REMOTE_WORKER_LOGS_MAX_HEIGHT_PX: f32 = 256.0;
pub const SUBMODULE_RESOLVED_HEIGHT_PX: f32 = 36.0;
pub const FORM_DIALOG_WIDTH_PX: f32 = 520.0;
pub const PREVIEW_VALUE_FIELD_WIDTH_PX: f32 = 220.0;
pub const RELEASE_DIALOG_HEIGHT_PX: f32 = 600.0;
pub const FORM_DIALOG_BODY_MAX_HEIGHT_PX: f32 = 560.0;
pub const SIGN_IN_BODY_HEIGHT_PX: f32 = 96.0;
pub const SIGN_IN_LINE_HEIGHT_PX: f32 = 20.0;
pub const AI_HELP_CONSENT_FACTS_HEIGHT_PX: f32 = 168.0;
pub const AI_HELP_CONSENT_FILE_ROW_PX: f32 = ROW_H_DENSE_PX;
pub const AI_HELP_CONSENT_FILE_LIST_HEIGHT_PX: f32 = 220.0;
pub const EXPLAIN_MODAL_WIDTH_PX: f32 = 560.0;
pub const EXPLAIN_MODAL_HEIGHT_PX: f32 = 480.0;
pub const ACCOUNT_PAGE_HEIGHT_PX: f32 = 400.0;
pub const MODEL_KEY_FORM_HEIGHT_PX: f32 = 512.0;
pub const MODEL_ICON_TILE_PX: f32 = 36.0;
pub const MODEL_SIGN_IN_HALF_BASIS_PX: f32 = 320.0;
pub const SPACE_FINGERPRINT_PX: f32 = 18.0;
pub const SECRET_FIELD_CLIPBOARD_CLEAR_DELAY: std::time::Duration =
    std::time::Duration::from_secs(60);
pub const FEEDBACK_DESCRIPTION_MIN_HEIGHT_PX: f32 = 96.0;
pub const LOG_ROW_PX: f32 = 16.0;
pub const CHECK_LOG_ROW_PX: f32 = 20.0;
pub const CHECK_LOG_MODAL_WIDTH_PX: f32 = 1100.0;
pub const CHECK_LOG_MODAL_HEIGHT_PX: f32 = 720.0;
pub const CHECK_LOG_NUMBER_WIDTH_PX: f32 = 56.0;
pub const CHECK_LOG_TIMESTAMP_WIDTH_PX: f32 = 104.0;
pub const CHECK_LOG_RULE_WIDTH_PX: f32 = 2.0;
pub const CHECK_LOG_GROUP_INDENT_PX: f32 = 16.0;
pub const CHECK_LOG_OUTLINE_WIDTH_PX: f32 = 220.0;
pub const CHECK_LOG_FIND_WIDTH_PX: f32 = 240.0;
pub const PAGE_MODAL_WIDTH_PX: f32 = 1320.0;
pub const PAGE_MODAL_HEIGHT_PX: f32 = 720.0;
pub const WORKTREES_ROW_HEIGHT_PX: f32 = 32.0;
pub const CODE_NOTES_MODAL_WIDTH_PX: f32 = 640.0;
pub const CODE_NOTES_MODAL_HEIGHT_PX: f32 = 520.0;
pub const FIT_MODAL_WIDTH_PX: f32 = 880.0;
pub const FIT_MODAL_HEIGHT_PX: f32 = 600.0;
pub const FIT_SUGGESTIONS_HEIGHT_PX: f32 = 200.0;
pub const CODE_NOTES_FIELD_HEIGHT_PX: f32 = 220.0;
pub const DISCARDS_MODAL_WIDTH_PX: f32 = 880.0;
pub const DISCARDS_MODAL_HEIGHT_PX: f32 = 620.0;
pub const DISCARDS_ROW_HEIGHT_PX: f32 = 36.0;
pub const SPLIT_MODAL_WIDTH_PX: f32 = 880.0;
pub const SPLIT_MODAL_HEIGHT_PX: f32 = 620.0;
pub const SPLIT_ROW_HEIGHT_PX: f32 = 36.0;
pub const SPLIT_BODY_HEIGHT_PX: f32 = 72.0;
pub const SPLIT_DETAIL_HEIGHT_PX: f32 = 120.0;
pub const DISCARDS_OPERATION_WIDTH_PX: f32 = 96.0;
pub const DISCARDS_SIZE_WIDTH_PX: f32 = 88.0;
pub const DISCARDS_TIME_WIDTH_PX: f32 = 140.0;
pub const DISCARDS_ACTIONS_WIDTH_PX: f32 = 216.0;
pub const REVISION_BROWSER_WIDTH_PX: f32 = 900.0;
pub const REVISION_BROWSER_HEIGHT_PX: f32 = 640.0;
pub const REVISION_BROWSER_ROW_HEIGHT_PX: f32 = 28.0;
pub const SUBMODULE_MODAL_WIDTH_PX: f32 = 860.0;
pub const SUBMODULE_MODAL_HEIGHT_PX: f32 = 640.0;
pub const SWITCH_DIALOG_WIDTH_PX: f32 = 640.0;
pub const SWITCH_DIALOG_HEIGHT_PX: f32 = 560.0;
pub const SUBMODULE_ROW_HEIGHT_PX: f32 = 32.0;
pub const SUBMODULE_ROW_AUTHOR_WIDTH_PX: f32 = 140.0;
pub const SUBMODULE_ROW_WHEN_WIDTH_PX: f32 = 56.0;
pub const SUBMODULE_ROW_SHA_WIDTH_PX: f32 = 64.0;
pub const WORKTREES_PATH_MAX_CHARS: usize = 48;
pub const PROVIDER_REFUSAL_MAX_CHARS: usize = 300;
pub const WORKTREES_BRANCH_WIDTH_PX: f32 = 180.0;
pub const WORKTREES_NAME_WIDTH_PX: f32 = 200.0;
pub const WORKTREES_MARK_WIDTH_PX: f32 = 12.0;
pub const WORKTREES_CHANGES_WIDTH_PX: f32 = 90.0;
pub const WORKTREE_OVERLAP_MARK_WIDTH_PX: f32 = 20.0;
pub const AGENT_MARK_SLOT_PX: f32 = 20.0;
pub const WORKTREE_OVERLAP_HINT_MAX_FILES: usize = 8;
pub const WORKTREE_OVERLAP_HINT_MAX_PARTNERS: usize = 4;
pub const WORKTREE_OVERLAP_NAME_MAX_CHARS: usize = 80;
pub const CHECK_LOG_LIST_FALLBACK_PX: f32 = CHECK_LOG_MODAL_WIDTH_PX - CHECK_LOG_OUTLINE_WIDTH_PX;
pub const CHECK_LOG_LINE_MAX_CHARS: usize = 2000;
pub const DIFF_LINE_MAX_CHARS: usize = 2000;
pub const MONO_ADVANCE_EM: f32 = 0.61;
pub const HSCROLLBAR_HEIGHT_PX: f32 = 6.0;
pub const HSCROLLBAR_MIN_THUMB_PX: f32 = 24.0;
pub const PROVIDER_REFERENCE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);
pub const PREVIEW_TABLET_WIDTH_PX: f32 = 768.0;
pub const PREVIEW_PHONE_WIDTH_PX: f32 = 390.0;
pub const PREVIEW_ROUTES_ROW_HEIGHT_PX: f32 = 32.0;
pub const PREVIEW_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
pub const PREVIEW_REPORT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);
pub const PREVIEW_PUBLISH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
pub const CHECK_LOG_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
pub const CHECK_LOG_BACKOFF_MAX_DOUBLINGS: u32 = 3;
pub const FEEDBACK_LOG_VIEWPORT_PX: f32 = 128.0;
pub const FEEDBACK_THUMBNAIL_PX: f32 = 56.0;
pub const FEEDBACK_THUMBNAIL_SIDE: u32 = 112;
pub const SOURCE_LIST_MAX_HEIGHT_PX: f32 = 220.0;
pub const SOURCE_LIST_MAX_ROWS: usize = 200;
pub const STASH_FILES_WIDTH_PX: f32 = 280.0;
pub const REMOTE_COMPLETION_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const TRAFFIC_LIGHT_X_PX: f32 = 10.0;
pub const TRAFFIC_LIGHT_Y_PX: f32 = 24.0;
pub const GRID_GAP_PX: f32 = 20.0;
pub const DEPENDENCY_DETAIL_WIDTH_PX: f32 = 420.0;
pub const DEPENDENCY_SIDEBAR_WIDTH_PX: f32 = 240.0;
pub const MENU_WIDTH_PX: f32 = 200.0;
pub const PR_QUERY_SUGGESTIONS_WIDTH_PX: f32 = 440.0;
pub const PR_QUERY_SUGGESTIONS_MAX_HEIGHT_PX: f32 = 320.0;
pub const PR_NOTICES_HEIGHT_PX: f32 = TYPE_ROW_PRIMARY_PX * TYPE_BODY_LINE;
pub const PR_QUERY_HINT_HEIGHT_PX: f32 = 28.0;
pub const HINT_LINE_HEIGHT_PX: f32 = 20.0;
pub const HINT_LINES: usize = 2;
pub const MESSAGE_NOTE_CHARS: usize = 240;
pub const PR_REVIEWER_SUGGESTIONS_WIDTH_PX: f32 = 320.0;
pub const PR_QUERY_SUGGESTION_AVATAR_PX: f32 = 16.0;
pub const TOAST_WIDTH_PX: f32 = 384.0;
pub const SPACE_32_PX: f32 = 32.0;
pub const NOTICE_SIZE_PX: (f32, f32) = (480.0, 200.0);
pub const DATA_FOLDER_NOTICE_SIZE_PX: (f32, f32) = (560.0, 300.0);
pub const TOAST_RIGHT_OFFSET_PX: f32 = 16.0;
pub const TOAST_STATUS_BAR_GAP_PX: f32 = 16.0;
pub const MESSAGE_HEADLINE_MAX_LINES: usize = 8;
pub const TOAST_DETAILS_MAX_HEIGHT_RATIO: f32 = 0.4;
pub const TOAST_BOTTOM_OFFSET_PX: f32 = STATUS_BAR_HEIGHT_PX + TOAST_STATUS_BAR_GAP_PX;
pub const TOAST_SUCCESS_DURATION: std::time::Duration = std::time::Duration::from_millis(5000);
pub const TOAST_NOTICE_DURATION: std::time::Duration = std::time::Duration::from_millis(5000);
pub const TOAST_ERROR_DURATION: std::time::Duration = std::time::Duration::from_millis(10_000);
pub const COPY_NOTICE_DURATION: std::time::Duration = std::time::Duration::from_millis(2000);
pub const COPY_NOTICE_PRIORITY: usize = 3;
pub const TOAST_QUEUE_LIMIT: usize = 20;
pub const TOAST_VISIBLE_LIMIT: usize = 3;
pub const MESSAGE_LIMIT: usize = 100;
pub const MESSAGE_VIEWPORT_MARGIN_PX: f32 = 12.0;
pub const SPACE_14_PX: f32 = 14.0;
pub const STATUS_PILL_HEIGHT_PX: f32 = 19.0;
pub const CHIP_PADDING_X_PX: f32 = 7.0;
pub const SOFT_BADGE_HEIGHT_PX: f32 = 16.0;
pub const TEXT_META_PX: f32 = 10.5;
pub const SOFT_BADGE_BACKGROUND_PERCENT: u32 = 14;
pub const DISABLED_OPACITY: f32 = 0.55;
pub const STATUS_DOT_PX: f32 = 8.0;
pub const COLOR_SWATCH_PX: f32 = 22.0;
pub const COLOR_SWATCH_RING_PX: f32 = 2.0;
pub const PANEL_BORDER_PX: f32 = 1.0;
pub const ISLAND_GAP_PX: f32 = 10.0;
pub const STAGE_CHROME_PX: f32 = PANE_RAIL_PX + 2.0 * ISLAND_GAP_PX;
pub const TOOLBAR_DIVIDER_HEIGHT_PX: f32 = 18.0;
pub const TOOLBAR_COMPACT_BELOW_PX: f32 = 1430.0;
pub const TOOLBAR_TABS_STATE_RESERVE_PX: f32 = 80.0;
pub const TOOLBAR_ACTION_TEXT_FROM_PX: f32 = 1770.0;
pub const TOOLBAR_COMMAND_TEXT_FROM_PX: f32 = 1610.0;
pub const TOOLBAR_STATE_RESERVE_PX: f32 = 200.0;
pub const TOOLBAR_COMPACT_ACTION_TEXT_FROM_PX: f32 = 1200.0;
pub const TOOLBAR_COMPACT_COMMAND_TEXT_FROM_PX: f32 = 1000.0;
pub const STATE_LABEL_MIN_WIDTH_PX: f32 = 32.0;
pub const STATE_TIGHT_BUTTONS: usize = 2;
pub const FOCUS_RING_PX: f32 = 2.0;
pub const SWITCHER_LABEL_MAX_WIDTH_PX: f32 = 180.0;
pub const SWITCHER_MIN_WIDTH_PX: f32 = 120.0;
pub const SWITCHER_TIGHT_MIN_WIDTH_PX: f32 = 72.0;
pub const SWITCHER_SHRINK_FIRST: f32 = 1000.0;
pub const SWITCHER_SHRINK_FROM_CHARS: usize = 9;
pub const SWITCHER_TIGHT_SHRINK_FROM_CHARS: usize = 3;
pub const STATE_LABEL_MAX_WIDTH_PX: f32 = 220.0;
pub const SPINNER_PERIOD_MS: u64 = 900;
pub const COMMAND_PANEL_WIDTH_PX: f32 = 520.0;
pub const RADIO_SIZE_PX: f32 = 14.0;
pub const RADIO_DOT_PX: f32 = 6.0;
pub const TOOLBAR_MENU_WIDTH_PX: f32 = 250.0;
pub const MENU_PADDING_PX: f32 = 4.0;
const NO_SHADOW_COLOR: u32 = 0x0000_0000;

pub fn island_shadow() -> BoxShadow {
    BoxShadow {
        color: rgba(NO_SHADOW_COLOR).into(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: false,
    }
}
const SHADOW_LG_COLOR: u32 = 0x0000_001a;
const SHADOW_LG_NEAR_OFFSET_Y_PX: f32 = 4.0;
const SHADOW_LG_NEAR_BLUR_PX: f32 = 6.0;
const SHADOW_LG_NEAR_SPREAD_PX: f32 = -4.0;
const SHADOW_LG_FAR_OFFSET_Y_PX: f32 = 10.0;
const SHADOW_LG_FAR_BLUR_PX: f32 = 15.0;
const SHADOW_LG_FAR_SPREAD_PX: f32 = -3.0;

fn shadow_layer(offset_y: f32, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: rgba(SHADOW_LG_COLOR).into(),
        offset: point(px(0.0), px(offset_y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

pub fn shadow_lg() -> Vec<BoxShadow> {
    vec![
        shadow_layer(SHADOW_LG_FAR_OFFSET_Y_PX, SHADOW_LG_FAR_BLUR_PX, SHADOW_LG_FAR_SPREAD_PX),
        shadow_layer(SHADOW_LG_NEAR_OFFSET_Y_PX, SHADOW_LG_NEAR_BLUR_PX, SHADOW_LG_NEAR_SPREAD_PX),
    ]
}

pub fn focus_ring_shadow() -> BoxShadow {
    BoxShadow {
        color: rgb(palette().accent).into(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(FOCUS_RING_PX),
        inset: true,
    }
}
pub const NAME_MIN_WIDTH_PX: f32 = 160.0;
pub const SEARCH_FIELD_MIN_WIDTH_PX: f32 = 240.0;
pub const QUEUE_COLUMN_BASIS_PX: f32 = 560.0;
pub const REPOSITORY_PATH_MAX_CHARS: usize = 40;
pub const ACTIVITY_RUN_LIMIT: usize = 5;
pub const ACTIVITY_PROGRAMME_LIMIT: usize = 5;
pub const QUEUE_ROW_ICON_PX: f32 = 28.0;
pub const STATUS_BAR_HEIGHT_PX: f32 = 28.0;
pub const TEXT_DETAIL_PX: f32 = 11.5;
pub const MESSAGE_POPOVER_WIDTH_PX: f32 = 512.0;
pub const MESSAGE_POPOVER_GAP_PX: f32 = 4.0;
pub const MONO_FONT_FAMILY: &str =
    if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };
pub const JOB_HISTORY_LIMIT: usize = 32;
pub const JOB_ROUTINE_VISIBLE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);
pub const CODE_INDEX_QUIET_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
pub const CONFLICT_CHOICES_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(500);
pub const CODE_SEARCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);
pub const JOB_STARTED_COMPLETED_UNITS: u32 = 0;
pub const REPO_PR_SEARCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const PR_SELECTION_SETTLE: std::time::Duration = std::time::Duration::from_millis(250);
pub const REPO_PR_AUTO_SYNC_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
pub const AUTOMATIC_FETCH_TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
pub const WORKING_QUIET_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
pub const REVIEWER_SEARCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const MESSAGE_INSIGHTS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const MESSAGE_INSIGHTS_IDLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
pub const READ_FAILURE_RETRIES: u32 = 1;
pub const READ_FAILURE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
pub const JOBS_ELAPSED_TICK: std::time::Duration = std::time::Duration::from_secs(1);
pub const RAIL_ITEM_SIZE_PX: f32 = 40.0;
pub const TRUSTED_ROOT_MIN_HEIGHT_PX: f32 = 72.0;
pub const PROGRESS_FULL_PERCENT: f32 = 100.0;
pub const PROGRESS_INDETERMINATE_FRACTION: f32 = 0.4;
pub const PROGRESS_TRACK_WIDTH_PX: f32 = 48.0;
pub const PROGRESS_TRACK_HEIGHT_PX: f32 = 4.0;
pub const JOBS_PANEL_WIDTH_PX: f32 = 392.0;
pub const SHORTCUTS_MODAL_WIDTH_PX: f32 = 420.0;
pub const OVERLAY_MAX_HEIGHT_FRACTION: f32 = 0.9;
pub const CONFIRM_MODAL_WIDTH_PX: f32 = 420.0;
pub const CONFIRMATION_LINES_MAX_HEIGHT_PX: f32 = 96.0;
pub const REVIEW_SUBMIT_DRAFTS_HEIGHT_PX: f32 = 240.0;
pub const GITVANE_SIGNIN_MODAL_WIDTH_PX: f32 = 420.0;
pub const GITVANE_SIGNIN_MODAL_HEIGHT_PX: f32 = 360.0;
pub const AGENT_TASK_MODAL_WIDTH_PX: f32 = 560.0;
pub const AGENT_TASK_MODAL_HEIGHT_PX: f32 = 640.0;
pub const AGENT_ACCESS_MODAL_WIDTH_PX: f32 = 560.0;
pub const AGENT_ACCESS_MODAL_HEIGHT_PX: f32 = 480.0;
pub const CONSENT_MODAL_WIDTH_PX: f32 = 600.0;
pub const COMPANION_MODAL_WIDTH_PX: f32 = 560.0;
pub const COMPANION_PAIRING_MODAL_HEIGHT_PX: f32 = 580.0;
pub const COMPANION_PHONE_MODAL_WIDTH_PX: f32 = 760.0;
pub const COMPANION_PHONE_MODAL_HEIGHT_PX: f32 = 840.0;
pub const COMPANION_PERMISSION_COLUMNS: u16 = 2;
pub const COMPANION_DETAILS_MODAL_HEIGHT_PX: f32 = 400.0;
pub const COMPANION_STATUS_SLOT_PX: f32 = 72.0;
pub const COMPANION_REFRESH_MS: u64 = 2000;
pub const COMPANION_COUNTDOWN_MS: u64 = 1000;
pub const DEPENDENCY_CONFIG_MODAL_WIDTH_PX: f32 = 860.0;
pub const DEPENDENCY_CONFIG_BODY_MAX_HEIGHT_PX: f32 = 420.0;
pub const CONSENT_LABEL_WIDTH_PX: f32 = 140.0;
pub const HEALTH_STATUS_WIDTH_PX: f32 = 136.0;
pub const HEALTH_NUMBER_WIDTH_PX: f32 = 44.0;
pub const PALETTE_WIDTH_PX: f32 = 520.0;
pub const PALETTE_HEIGHT_PX: f32 = 460.0;
pub const PALETTE_TYPO_MIN_CHARS: usize = 4;
pub const PALETTE_TWO_TYPOS_MIN_CHARS: usize = 8;
pub const PALETTE_HISTORY_MIN_CHARS: usize = 3;
pub const PALETTE_COMMIT_PAGE: u32 = 2_000;
pub const PALETTE_SEARCH_DELAY: std::time::Duration = std::time::Duration::from_millis(150);
pub const PALETTE_FILE_CHUNK: usize = 2_000;
pub const MODEL_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
pub const MODEL_LOGIN_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
pub const MODEL_MIN_CONCURRENCY: usize =
    shared_types::account_registry::DEFAULT_ACCOUNT_CONCURRENCY_CAP;
pub const PROFILE_WRITER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
pub const NOTIFICATION_TICK: std::time::Duration = std::time::Duration::from_secs(5);
pub const NOTIFICATION_PULL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
pub const NOTIFICATION_RUN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
pub const NOTIFICATION_SHOWN_LINES: usize = 4;
pub const UPDATE_CHECK_FIRST_DELAY: std::time::Duration = std::time::Duration::from_secs(20);
pub const UPDATE_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
pub const UPDATE_CHECK_WAKE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30 * 60);
pub const AUTOMATIC_REVIEW_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);
pub const AUTOMATIC_REVIEW_PROGRESS_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(2);
pub const DUE_BUILD_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
pub const SIDEBAR_HEADER_HEIGHT_PX: f32 = 36.0;
pub const CHIP_GAP_PX: f32 = 5.0;
pub const SIDEBAR_BOTTOM_PADDING_PX: f32 = 24.0;
pub const HEAD_CHIP_HEIGHT_PX: f32 = 28.0;
pub const COUNT_BADGE_TONE_BG_PERCENT: u32 = 16;
pub const TREE_HEADER_HEIGHT_PX: f32 = 48.0;
pub const TREE_TITLE_TEXT_PX: f32 = 16.0;
pub const DIFF_DEFAULT_HEIGHT_PX: f32 = 360.0;
pub const DIFF_MIN_HEIGHT_PX: f32 = 140.0;
pub const DIFF_MAX_HEIGHT_PX: f32 = 640.0;
const _: () = assert!(TABLE_HEADER_H_PX == ROW_H_PX);
pub const REF_ROW_INDENT_PX: f32 = 14.0;
pub const REF_ROW_INSET_PX: f32 = 4.0;
pub const REF_ROW_HEAD_BAR_PX: f32 = 2.0;
pub const REVIEW_COMMIT_ROW_HEIGHT_PX: f32 = 44.0;
pub const COMMIT_ROW_HEIGHT_PX: f32 = 28.0;
pub const DETAIL_LIST_CHILD_INDEX: usize = 2;
pub const COMMIT_OVERSCAN_ROWS: usize = 8;
pub const GRAPH_ROW_CACHE_LIMIT: usize = 2048;
pub const REVIEW_PARSED_FILES_CAPACITY: usize = 64;
pub const SYNTAX_SIDE_BYTES_LIMIT: usize = 262_144;
pub const SYNTAX_SOURCES_CAPACITY: usize = 64;
pub const COMMIT_INITIAL_VIEWPORT_ROWS: usize = 40;
pub const COMMIT_PREFETCH_VIEWPORTS: usize = 3;
pub const PR_FILTER_POPOVER_WIDTH_PX: f32 = 520.0;
pub const PR_FILTER_POPOVER_MIN_HEIGHT_PX: f32 = 420.0;

pub const CENTRE_TAB_HEIGHT_PX: f32 = 24.0;
pub const REVIEW_CALLOUT_PADDING_X_PX: f32 = 11.0;
pub const INLINE_GROUP_GAP_PX: f32 = 9.0;
pub const REVIEW_ORDER_CIRCLE_PX: f32 = 22.0;
pub const HISTORY_MENU_WIDTH_PX: f32 = 210.0;

pub const GRAPH_LANE_WIDTH_PX: f32 = 10.0;
pub const GRAPH_VISIBLE_LANES: usize = 12;
pub const GRAPH_RAIL_WIDTH_PX: f32 = GRAPH_LANE_WIDTH_PX * (GRAPH_VISIBLE_LANES as f32 + 1.0);
pub const GRAPH_EDGE_WIDTH_PX: f32 = 2.0;
pub const GRAPH_RAIL_MIN_PX: f32 = 48.0;
pub const GRAPH_OVERFLOW_DASH_PX: [f32; 2] = [3.0, 3.0];
pub const GRAPH_CURVE_STEPS: usize = 12;
pub const GRAPH_HOVER_DIM_OPACITY: f32 = 0.3;
pub const GRAPH_HOVER_DELAY_MS: u64 = 500;
pub const GRAPH_LANE_COLORS: [u32; 12] = [
    0x60a5fa, 0xf472b6, 0x34d399, 0xfbbf24, 0xa78bfa, 0xf87171, 0x22d3ee, 0xfb923c, 0x818cf8,
    0xa3e635, 0xe879f9, 0x2dd4bf,
];
pub const GRAPH_LABEL_TEXT: u32 = 0x0b0d12;
const BRANCH_HASH_OFFSET: u64 = 0xcbf29ce484222325;
const BRANCH_HASH_PRIME: u64 = 0x100000001b3;
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
pub const REMOTE_BRANCH_PREFIX: &str = "refs/remotes/";

pub fn local_branch_ref(name: &str) -> String {
    format!("{LOCAL_BRANCH_PREFIX}{name}")
}

pub fn branch_name(name: &str) -> &str {
    let local = name.strip_prefix(LOCAL_BRANCH_PREFIX);
    let remote = name.strip_prefix(REMOTE_BRANCH_PREFIX).and_then(|remote| remote.split_once('/'));
    local.or(remote.map(|(_, branch)| branch)).map_or(name, |branch| branch)
}

pub const TRUNK_COLOR: usize = 0;

pub fn branch_color_index(name: &str, default_branch: Option<&str>) -> usize {
    let name = branch_name(name);
    if default_branch.map_or_else(
        || engine_git::DEFAULT_BRANCH_NAMES.contains(&name),
        |default| branch_name(default) == name,
    ) {
        return TRUNK_COLOR;
    }
    let hash = name.bytes().fold(BRANCH_HASH_OFFSET, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(BRANCH_HASH_PRIME)
    });
    1 + (hash % (GRAPH_LANE_COLORS.len() - 1) as u64) as usize
}

pub const GRAPH_COLUMN_COUNT: usize = 6;
pub const GRAPH_MESSAGE_DEFAULT_PX: f32 = 360.0;
pub const GRAPH_COLUMN_DEFAULT_PX: [f32; GRAPH_COLUMN_COUNT] =
    [180.0, GRAPH_RAIL_WIDTH_PX, GRAPH_MESSAGE_DEFAULT_PX, 112.0, 72.0, 74.0];
pub const GRAPH_COLUMN_MIN_PX: [f32; GRAPH_COLUMN_COUNT] =
    [140.0, GRAPH_RAIL_MIN_PX, 180.0, 80.0, 48.0, 56.0];
pub const GRAPH_COLUMN_MAX_PX: [f32; GRAPH_COLUMN_COUNT] =
    [600.0, GRAPH_RAIL_WIDTH_PX, 1600.0, 400.0, 200.0, 400.0];
pub const GRAPH_INSIGHTS_HEIGHT_PX: f32 = 44.0;
pub const GRAPH_INSIGHTS_BAR_GAP_PX: f32 = 1.0;
pub const GRAPH_INSIGHTS_TOGGLE_INSET_PX: f32 = 4.0;
pub const GRAPH_ROW_ACCENT_BAR_PX: f32 = 2.0;
pub const GRAPH_HEAT_STRIPE_PX: f32 = 4.0;
pub const TEXT_10_PX: f32 = 10.0;
pub const CODE_SEARCH_MAX_PATTERN_BYTES: usize = 4096;
pub const COMPARE_MAX_REVISION_BYTES: usize = 256;
pub const CODE_SEARCH_PANEL_HEIGHT_PX: f32 = 220.0;
pub const OWNERSHIP_LIST_MAX_HEIGHT_PX: f32 = 160.0;
pub const REF_CHIP_LIMIT: usize = 1;
pub const REF_CHIP_HEIGHT_PX: f32 = 19.0;
pub const REF_LABEL_MAX_CHARS: usize = 18;
pub const REF_LABEL_MIN_PREFIX_CHARS: usize = 3;
pub const PR_BRANCH_WIDTH_PX: f32 = 144.0;
pub const WORKTREE_PATH_MAX_CHARS: usize = 48;
pub const GRAPH_MENU_ROW_HEIGHT_PX: f32 = 40.0;
pub const BRANCH_CARD_WIDTH_PX: f32 = 300.0;
pub const GRAPH_MENU_MAX_HEIGHT_PX: f32 = 300.0;
pub const SHORT_SHA_LEN: usize = 7;
pub const CONTENT_HASH_LEN: usize = 12;
pub const GRAPH_MENU_WIDTH_PX: f32 = 360.0;
pub const DIFF_AUTOSCROLL_EDGE_PX: f32 = 24.0;
pub const DIFF_AUTOSCROLL_PX_PER_SECOND: f32 = 480.0;
pub const DIFF_AUTOSCROLL_MAX_FRAME_SECONDS: f32 = 0.05;
pub const DIFF_AUTOSCROLL_FIRST_FRAME_SECONDS: f32 = 1.0 / 60.0;
pub const DIFF_GUTTER_WIDTH_PX: f32 = 56.0;
pub const DIFF_MARKER_WIDTH_PX: f32 = 20.0;
pub const DIFF_BAR_WIDTH_PX: f32 = 2.0;
pub const DIFF_TAB_WIDTH: usize = 4;
pub const DEPENDENCY_TOKEN_UNDERLINE_PX: f32 = 1.0;
pub const DIFF_STICKY_MIN_HUNKS: usize = 2;
pub const DIFF_CONTEXT_LINES_PER_REQUEST: u32 = 20;
pub const DIFF_IMAGE_BLOCK_ROWS: usize = 8;
pub const TABLE_CONTEXT_ROWS: usize = 3;
pub const TABLE_CELL_MIN_CHARS: usize = 4;
pub const TABLE_CELL_MAX_CHARS: usize = 48;
pub const DIFF_UASSET_TABLE_ROWS: usize = 10;
pub const DIFF_UASSET_LISTED_LINES: usize = 200;
pub const DIFF_UASSET_BLOCK_ROWS: usize = DIFF_IMAGE_BLOCK_ROWS + DIFF_UASSET_TABLE_ROWS;
pub const DIFF_SOUND_BLOCK_ROWS: usize = 16;
pub const SOUND_PICTURE_HEIGHT_PX: f32 = 120.0;
pub const SOUND_WAVE_ROWS: u32 = 64;
pub const SOUND_SPECTRUM_STOPS: [u32; 4] = [0x14121c, 0x3b4cca, 0xd9468f, 0xffd166];
pub const SOUND_WAVE_COLOR: u32 = 0x6ee7b7;
pub const SOUND_LOUDER_COLOR: u32 = 0xff6b6b;
pub const SOUND_QUIETER_COLOR: u32 = 0x4dabf7;
pub const SOUND_DIFFERENCE_GAIN: f32 = 3.0;
pub const SOUND_SEEK_STEP_SECONDS: f32 = 0.01;
pub const SOUND_TICK_MS: u64 = 50;
pub const SOUND_RELEASE_AFTER_MS: u64 = 1500;
pub const DIFF_COMPOSER_ROWS: usize = 8;
pub const DIFF_BINARY_BLOCK_ROWS: usize = 5;
pub const LFS_DOWNLOAD_BUTTON_W_PX: f32 = 180.0;
pub const INLINE_THREAD_MAX_ROWS: usize = 24;
pub const INLINE_THREAD_HEADER_ROWS: usize = 1;
pub const INLINE_THREAD_LABEL_ROWS: usize = 1;
pub const INLINE_THREAD_COMMENT_CHROME_ROWS: usize = 2;
pub const INLINE_THREAD_COLLAPSED_COMMENT_ROWS: usize = 1;
pub const INLINE_THREAD_MINIMIZE_PROMPT_EXTRA_ROWS: usize = 1;
pub const INLINE_THREAD_MINIMIZE_PROMPT_HEIGHT_PX: f32 =
    ROW_H_DENSE_PX * (1 + INLINE_THREAD_MINIMIZE_PROMPT_EXTRA_ROWS) as f32;
pub const INLINE_THREAD_WRAP_CHARS: usize = 100;
pub const INLINE_THREAD_CARD_WRAP_CHARS: usize = 64;
pub const INLINE_THREAD_HUNK_ROWS: usize = 4;
pub const INLINE_THREAD_INDENT_PX: f32 = 24.0;
pub const IMAGE_SWIPE_MIN_PERCENT: f32 = 0.0;
pub const IMAGE_SWIPE_STEP_PERCENT: f32 = 1.0;
pub const IMAGE_SWIPE_START_PERCENT: f32 = 50.0;
pub const IMAGE_SWIPE_MAX_PERCENT: f32 = 100.0;
pub const SLIDER_TRACK_HEIGHT_PX: f32 = 4.0;
pub const SLIDER_THUMB_PX: f32 = 12.0;
pub const SLIDER_HIT_HEIGHT_PX: f32 = 16.0;
pub const PANE_RAIL_WIDTH_PX: f32 = 44.0;
pub const DETAIL_TREE_INDENT_PX: f32 = 12.0;
pub const REVIEW_HEADER_HEIGHT_PX: f32 = 76.0;
pub const REVIEW_HEADER_TITLE_HEIGHT_PX: f32 = 40.0;
pub const REVIEW_HEADER_META_HEIGHT_PX: f32 = 24.0;
pub const REVIEW_HEADER_PADDING_Y_PX: f32 =
    (REVIEW_HEADER_HEIGHT_PX - REVIEW_HEADER_TITLE_HEIGHT_PX - REVIEW_HEADER_META_HEIGHT_PX) / 2.0;
pub const REVIEW_ACTION_HAIRLINE_HEIGHT_PX: f32 = 18.0;
pub const REVIEW_TREE_DEFAULT_WIDTH_PX: f32 = 320.0;
pub const REVIEW_TREE_MIN_WIDTH_PX: f32 = 220.0;
pub const REVIEW_TREE_MAX_WIDTH_PX: f32 = 480.0;
pub const REVIEW_SIDE_DEFAULT_WIDTH_PX: f32 = 420.0;
pub const REVIEW_SIDE_MIN_WIDTH_PX: f32 = 300.0;
pub const REVIEW_SIDE_MAX_WIDTH_PX: f32 = 4096.0;
pub const REVIEW_PREVIEW_DEFAULT_WIDTH_PX: f32 = 640.0;
pub const REVIEW_PREVIEW_MIN_WIDTH_PX: f32 = 320.0;
pub const REVIEW_THREAD_MIN_HEIGHT_PX: f32 = 52.0;
pub const REVIEW_PROGRESS_LINE_HEIGHT_PX: f32 = 2.0;
pub const REVIEW_PROGRESS_LINE_FRACTION: f32 = 0.35;
pub const COMPOSER_SUMMARY_MIN_HEIGHT_PX: f32 = 28.0;
pub const COMPOSER_DESCRIPTION_MIN_HEIGHT_PX: f32 = 56.0;
pub const DIFF_HEADER_COMPACT_BELOW_PX: f32 = 960.0;
pub const DIFF_HEADER_NAME_CHARS: usize = 14;
pub const COMMIT_DOCK_MIN_PX: f32 = 232.0;
pub const COMMIT_DOCK_DEFAULT_PX: f32 = 280.0;
pub const COMMIT_DOCK_MAX_PX: f32 = 900.0;
pub const COMMIT_DOCK_KEY_STEP_PX: f32 = 20.0;
pub const COMMIT_DOCK_FILES_MIN_PX: f32 = 90.0;
pub const COMMIT_DOCK_ROW_PX: f32 = 30.0;
pub const COMMIT_DOCK_SUMMARY_PX: f32 = 36.0;
pub const COMMIT_DOCK_BUTTON_PX: f32 = 34.0;
pub const COMMIT_DOCK_MORE_PX: f32 = 36.0;
pub const COMMIT_DOCK_MENU_WIDTH_PX: f32 = 270.0;
pub const SPLIT_FOLD_SLACK_PX: f32 = 70.0;
pub const SPLIT_UNFOLD_DRAG_PX: f32 = 12.0;
pub const ISSUE_COMMENT_MIN_HEIGHT_PX: f32 = 96.0;
pub const POLICY_REASON_MIN_HEIGHT_PX: f32 = 56.0;
pub const SOURCE_EDITOR_MIN_HEIGHT_PX: f32 = 120.0;
pub const REVIEW_BODY_MIN_HEIGHT_PX: f32 = 120.0;
pub const REVIEW_PENDING_EDIT_HEIGHT_PX: f32 = 80.0;
pub const DETAIL_SUBJECT_LINE_HEIGHT: f32 = 1.35;
pub const DETAIL_IDENTITY_LINE_HEIGHT: f32 = 1.3;
pub const DETAIL_IDENTITY_NAME_TEXT_PX: f32 = 12.5;
pub const DETAIL_HASH_LABEL_WIDTH_PX: f32 = 44.0;
pub const AVATAR_DETAIL_PX: f32 = 26.0;
pub const AVATAR_GRAPH_PX: f32 = 20.0;
pub const AVATAR_GRADIENT_ANGLE_DEG: f32 = 135.0;
pub const CONFLICT_PANE_MAX_LINES: usize = 500;
pub const CONFLICT_PANES_MIN_HEIGHT_PX: f32 = 260.0;
pub const LIST_OVERDRAW_PX: f32 = 300.0;
pub const CONFLICT_HUNKS_HEIGHT_PX: f32 = 144.0;
pub const FIND_FIELD_MIN_WIDTH_PX: f32 = 240.0;
pub const CONFLICT_HISTORY_LIMIT: usize = 50;
pub const CONFLICT_OVERVIEW_WIDTH_PX: f32 = 10.0;
pub const CONFLICT_OVERVIEW_TICK_PX: f32 = 14.0;
pub const CONFLICT_OVERVIEW_MIN_TICK_PX: f32 = 2.0;
pub const CONFLICT_HUNKS_MIN_WIDTH_PX: f32 = 640.0;
pub const CONFLICT_LINE_PICKER_MIN_WIDTH_PX: f32 = 320.0;
pub const CONFLICT_TAKE_LABEL_MAX_CHARS: usize = 28;
pub const CONFLICTS_LEAVE_MODAL_HEIGHT_PX: f32 = 200.0;
pub const ISSUE_ID_WIDTH_PX: f32 = 84.0;
pub const ISSUE_STATE_WIDTH_PX: f32 = 96.0;
pub const ISSUE_ASSIGNEE_WIDTH_PX: f32 = 96.0;
pub const ISSUE_SOURCE_WIDTH_PX: f32 = 96.0;
pub const ISSUE_UPDATED_WIDTH_PX: f32 = 72.0;
pub const ISSUE_ACTIONS_WIDTH_PX: f32 = 84.0;
pub const ISSUE_AVATAR_PX: f32 = 20.0;
pub const ISSUE_TAG_LIMIT: usize = 2;
pub const ISSUE_TAG_MAX_WIDTH_PX: f32 = 128.0;
pub const ISSUE_TITLE_MIN_WIDTH_PX: f32 = 160.0;
pub const REPO_PR_REVIEWER_AVATARS_MAX: usize = 3;
pub const REPO_PR_ROW_LABELS_MAX: usize = 2;
pub const REVIEW_THREAD_PREVIEW_GRAPHEMES: usize = 70;
pub const REPO_PR_COMPACT_META_MAX_FRACTION: f32 = 0.45;
pub const REBASE_ACTION_WIDTH_PX: f32 = 112.0;
pub const REBASE_WHEN_WIDTH_PX: f32 = 120.0;
pub const REBASE_MESSAGE_MIN_HEIGHT_PX: f32 = 56.0;
pub const MULTIPLAN_NOTE_MIN_HEIGHT_PX: f32 = 56.0;
pub const MULTIPLAN_NAME_FIELD_WIDTH_PX: f32 = 280.0;
pub const MULTIPLAN_WINDOW_FIELD_WIDTH_PX: f32 = 120.0;
pub const MULTIPLAN_POPOVER_WIDTH_PX: f32 = 420.0;
pub const MULTIPLAN_STEP_COLUMN_WIDTH_PX: f32 = 264.0;
pub const MULTIPLAN_TITLE_MIN_WIDTH_PX: f32 = 120.0;
pub const MULTIPLAN_GOAL_MIN_WIDTH_PX: f32 = 160.0;
pub const MULTIPLAN_LABEL_LINES: usize = 2;
pub const FLOW_NODE_LABEL_LINES: usize = 1;
pub const MULTIPLAN_RELATES_DASH_PX: (f32, f32) = (2.0, 4.0);
pub const MULTIPLAN_LEGEND_SWATCH_PX: f32 = 20.0;
pub const MULTIPLAN_LEGEND_DASHES: usize = 4;
pub const MULTIPLAN_HULL_PADDING_PX: f32 = 40.0;
pub const MULTIPLAN_MOTION_MS: u64 = 280;
pub const MULTIPLAN_REVISION_SLIDER_WIDTH_PX: f32 = 280.0;
pub const MULTIPLAN_BAND_GAP_ROWS: usize = 1;
pub const MULTIPLAN_DIMMED_OPACITY: f32 = 0.85;
pub const MULTIPLAN_DIMMED_EDGE_OPACITY: f32 = 0.35;
pub const MULTIPLAN_UNDIMMED_OPACITY: f32 = 1.0;
pub const MULTIPLAN_CARD_WAITS: usize = 2;
pub const MULTIPLAN_FOCUS_LINKS: usize = 8;
pub const MULTIPLAN_EDGE_LABEL_MAX_CHARS: usize = 48;
pub const MULTIPLAN_COLUMN_GAP_PX: f32 = 48.0;
pub const MULTIPLAN_LABELLED_COLUMN_GAP_PX: f32 = 168.0;
pub const MULTIPLAN_GRAPH_HEIGHT_PX: f32 = 560.0;
pub const MULTIPLAN_NEARBY_MAX_HEIGHT_PX: f32 = 320.0;
pub const MULTIPLAN_REPOSITORIES_MAX_HEIGHT_PX: f32 = 160.0;
pub const MULTIPLAN_FAR_LABEL_RATIO: f32 = 1.7;
pub const MULTIPLAN_QUEUE_WIDTH_PX: f32 = 320.0;
pub const MULTIPLAN_COLUMN_HEADER_PX: f32 = 24.0;
pub const MULTIPLAN_STEP_CIRCLE_PX: f32 = 20.0;
pub const MULTIPLAN_PRESENCE_AVATAR_PX: f32 = 24.0;
pub const PRESENCE_CURSOR_PX: f32 = 10.0;
pub const PRESENCE_OUTLINE_GAP_PX: f32 = 3.0;
pub const PRESENCE_NAME_MAX_WIDTH_PX: f32 = 160.0;
pub const MULTIPLAN_SKELETON_ROWS: usize = 6;
pub const MULTIPLAN_SKELETON_WIDTH_FRACTION: f32 = 0.8;
pub const INTEGRATION_COMMITS_MAX_HEIGHT_PX: f32 = 150.0;
pub const STAT_BAR_CELLS: usize = 5;
pub const STAT_CELL_WIDTH_PX: f32 = 11.0;
pub const STAT_CELL_HEIGHT_PX: f32 = 8.0;
pub const FILE_STATUS_COLUMN_PX: f32 = 20.0;
pub const WORKING_ROW_ACTION_PX: f32 = 28.0;
pub const WORKING_ROW_INSET_PX: f32 = 8.0;
pub const WORKING_LIST_MIN_HEIGHT_PX: f32 = COMMIT_ROW_HEIGHT_PX * 3.0;
pub const WORKING_TREE_MIN_HEIGHT_PX: f32 = WORKING_LIST_MIN_HEIGHT_PX * 2.0;
pub const REVEAL_SPRING_STIFFNESS: f32 = 900.0;
pub const REVEAL_SPRING_DAMPING: f32 = 70.0;
pub const REVEAL_SPRING_MASS: f32 = 1.0;
pub const STATUS_CODE_WIDTH_PX: f32 = 15.0;
pub const INSPECTION_SHA_WIDTH_PX: f32 = 72.0;
pub const INSPECTION_AUTHOR_WIDTH_PX: f32 = 120.0;
pub const INSPECTION_DATE_WIDTH_PX: f32 = 120.0;
pub const INSPECTION_SUMMARY_WIDTH_PX: f32 = 220.0;
pub const BLAME_GUTTER_WIDTH_PX: f32 = 236.0;
pub const BLAME_HEAT_WIDTH_PX: f32 = 3.0;
const TABULAR_FIGURES_TAG: &str = "tnum";
pub const BLAME_SHA_WIDTH_PX: f32 = 52.0;
pub const BLAME_AVATAR_PX: f32 = 14.0;
pub const BLAME_DIMMED_OPACITY: f32 = 0.5;
pub const BLAME_HIGHLIGHT_OPACITY: f32 = 0.14;
pub const BLAME_HEAT_NEWEST_OPACITY: f32 = 1.0;
pub const BLAME_HEAT_STEPS: [(i64, f32); 4] = [(1, 0.75), (3, 0.5), (10, 0.3), (30, 0.15)];
pub const TOGGLE_WIDTH_PX: f32 = 36.0;
pub const TOGGLE_HEIGHT_PX: f32 = 20.0;
pub const TOGGLE_KNOB_PX: f32 = 16.0;
pub const FETCH_AGE_WIDTH_PX: f32 = 240.0;
pub const SETTINGS_CONTROL_WIDTH_PX: f32 = 320.0;
pub const SETTINGS_ROW_DETAIL_GROW: f32 = 1.0;
pub const SETTINGS_ROW_DETAIL_BASIS_PX: f32 = 220.0;
pub const SETTINGS_ROW_MIN_HEIGHT_REMS: f32 = 3.5;
pub const SETTINGS_VALUE_LABEL_WIDTH_PX: f32 = 180.0;
pub const QR_SIDE_PX: f32 = 360.0;
pub const QR_LIGHT: u32 = 0xffffff;
pub const QR_DARK: u32 = 0x000000;
pub const SETTINGS_NUMBER_FIELD_MIN_WIDTH_PX: f32 = 120.0;
pub const SETTINGS_SLIDER_WIDTH_PX: f32 = 160.0;
pub const SETTINGS_NUMBER_CHAR_PX: f32 = 8.5;
pub const FLOW_IMPORT_TEXT_MIN_HEIGHT_PX: f32 = 160.0;
pub const STACK_TREE_NAME_MAX_PX: f32 = 320.0;
pub const STACK_NUMBER_COLUMN_PX: f32 = 28.0;
pub const STACK_PULL_REQUEST_COLUMN_PX: f32 = 144.0;
pub const STACK_CI_COLUMN_PX: f32 = 112.0;
pub const STACK_SYNC_COLUMN_PX: f32 = 240.0;
pub const STACK_LAYER_COLUMN_MIN_PX: f32 = 200.0;
pub const STACK_LANE_SPARE: usize = 4;
pub const STACK_RAIL_BADGE_LIMIT: usize = 2;
pub const STACK_SKELETON_ROWS: usize = 9;
pub const STACK_RAIL_SKELETON_ROWS: usize = 4;
pub const STACK_TITLE_MAX_LINES: usize = 2;
pub const DASHBOARD_RECENTS_GROW: f32 = 1.5;
pub const STACK_PULL_REQUEST_DETAIL_HEIGHT_PX: f32 = 640.0;
pub const STACK_EMPTY_HERO_TEXT_MAX_PX: f32 = 520.0;
pub const STACK_PLAN_MAX_WIDTH_PX: f32 = 720.0;
pub const STACK_PLAN_PICKER_MAX_HEIGHT_PX: f32 = 180.0;
pub const PURGE_FIELD_MIN_HEIGHT_PX: f32 = 72.0;
pub const CONTEXT_MENU_WIDTH_PX: f32 = 360.0;
pub const INSIGHTS_HEAT_ROW_PX: f32 = 14.0;
pub const INSIGHTS_BAR_INSET_PX: f32 = 0.5;
pub const INSIGHTS_BAR_MAX_WIDTH_PX: f32 = 32.0;
pub const INSIGHTS_HEAT_OPACITY: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
pub const INSIGHTS_FIELD_WIDTH_PX: f32 = 240.0;
pub const INSIGHTS_BAR_HEIGHT_PX: f32 = 200.0;
pub const INSIGHTS_AXIS_LABEL_HALF_PX: f32 = 7.0;
pub const INSIGHTS_AXIS_CHAR_PX: f32 = 7.0;
pub const INSIGHTS_STAT_SKELETON_WIDTH: f32 = 0.4;
pub const INSIGHTS_WEEKDAY_GUTTER_PX: f32 = 32.0;
pub const INSIGHTS_X_LABEL_HEIGHT_PX: f32 = 16.0;
pub const INSIGHTS_STACK_BELOW_PX: f32 = 1100.0;
pub const INSIGHTS_PAIR_TILES_BELOW_PX: f32 = 1400.0;
pub const INSIGHTS_TILES_PER_PAIRED_ROW: usize = 2;
pub const INSIGHTS_STAT_SPARK_WIDTH_PX: f32 = 120.0;
pub const INSIGHTS_SPARK_HEIGHT_PX: f32 = 28.0;
pub const INSIGHTS_SPARK_GAP_PX: f32 = 1.0;
pub const INSIGHTS_SPARK_MIN_PX: f32 = 2.0;
pub const INSIGHTS_SKELETON_HEIGHT_PX: f32 = 96.0;
pub const INSIGHTS_STATE_HEIGHT_PX: f32 = 96.0;
pub const SKELETON_LINE_HEIGHT_PX: f32 = 12.0;
pub const ISSUE_CARD_SKELETON_LONG: f32 = 0.9;
pub const ISSUE_CARD_SKELETON_SHORT: f32 = 0.6;
pub const AI_HELP_LOADING_HEIGHT_PX: f32 = 360.0;
pub const AI_HELP_LOADING_ROWS: usize = 6;
pub const PR_SKELETON_ROWS: usize = 8;
pub const REPO_PR_LOCAL_MODAL_HEIGHT_PX: f32 = 360.0;
pub const NEW_PR_MODAL_WIDTH_PX: f32 = 720.0;
pub const NEW_PR_CHIP_NAME_WIDTH_PX: f32 = 160.0;
pub const NEW_PR_MODAL_HEIGHT_PX: f32 = 560.0;
pub const NEW_PR_BODY_HEIGHT_PX: f32 = 160.0;
pub const REPO_PR_LOCAL_MAX_HEIGHT_FRACTION: f32 = 0.5;
pub const PR_DETAIL_SKELETON_LINES: usize = 6;
pub const REPOSITORY_SKELETON_SIDEBAR_ROWS: usize = 14;
pub const REPOSITORY_SKELETON_GRAPH_ROWS: usize = 24;
pub const PR_SKELETON_ROW_WIDTHS: [f32; 3] = [0.85, 0.65, 0.75];
pub const REVIEW_SKELETON_FILES: usize = 6;
pub const REVIEW_SKELETON_DIFF_LINES: usize = 14;
pub const REVIEW_SKELETON_SIDE_LINES: usize = 5;
pub const REVIEW_SKELETON_WIDTHS: [f32; 5] = [0.9, 0.6, 0.75, 0.45, 0.8];
pub const INSIGHTS_BAR_X_LABELS: usize = 8;
pub const INSIGHTS_HOUR_LABEL_STRIDE: usize = 3;
pub const INSIGHTS_SPARK_ZERO_OPACITY: f32 = 0.25;
pub const INSIGHTS_LEGEND_PX: f32 = 10.0;
pub const INSIGHTS_WEEKDAY_LABEL_STRIDE: usize = 2;
pub const INSIGHTS_DEPENDENCY_ROWS: usize = 8;
pub const INSIGHTS_SPAN_STAT: f32 = 3.0;
pub const INSIGHTS_SPAN_FULL: f32 = 12.0;
pub const INSIGHTS_SPAN_WIDE: f32 = 8.0;
pub const INSIGHTS_SPAN_NARROW: f32 = 4.0;
pub const INSIGHTS_SPAN_HALF: f32 = 6.0;
pub const CI_NAME_WIDTH_PX: f32 = 120.0;
pub const CI_COLUMN_WIDTH_PX: f32 = 54.0;
pub const INSIGHTS_CI_RUNS_PER_CHECK: usize = 5;
pub const CI_BAR_HEIGHT_PX: f32 = 6.0;

pub const INFO_CARD_WIDTH_PX: f32 = 320.0;
pub const INFO_CARD_PRIORITY: usize = 2;
pub const TOOLTIP_MIN_WIDTH_PX: f32 = 96.0;
pub const TOOLTIP_MAX_WIDTH_PX: f32 = 360.0;
pub const TOOLTIP_CONTENT_WIDTH_PX: f32 =
    TOOLTIP_MAX_WIDTH_PX - 2.0 * (SPACE_8_PX + PANEL_BORDER_PX);
pub const TOOLTIP_LABEL_WIDTH_PX: f32 = 56.0;
pub const COMMIT_CARD_WIDTH_PX: f32 = 380.0;
pub const DEPENDENCY_CARD_BODY_MAX_HEIGHT_PX: f32 = HOVERCARD_SAFE_HEIGHT_PX;
pub const DEPENDENCY_CARD_MIN_WIDTH_PX: f32 = 240.0;
pub const COMMIT_CARD_OPEN_DELAY_MS: u64 = HOVERCARD_OPEN_MS;
pub const COMMIT_CARD_CLOSE_DELAY_MS: u64 = HOVERCARD_CLOSE_MS;
pub const COMMIT_CARD_BODY_MAX_HEIGHT_PX: f32 = 144.0;
pub const COMMIT_CARD_AVATAR_PX: f32 = 24.0;
pub const COMMENT_CARD_FOLD_HEIGHT_PX: f32 = 220.0;
pub const COMMENT_LONG_CHARS_THRESHOLD: usize = 640;
pub const FLOW_RUN_BRIEF_MIN_HEIGHT_PX: f32 = 72.0;
pub const FLOW_RUN_PLAN_MIN_HEIGHT_PX: f32 = 120.0;
pub const FLOW_RUN_COLUMN_STATUS_PX: f32 = 20.0;
pub const FLOW_RUN_COLUMN_BRANCH_PX: f32 = 140.0;
pub const FLOW_SIDE_WIDTH_PX: f32 = 320.0;
pub const FLOW_RECENT_RUNS: usize = 3;
pub const FLOW_RUN_COLUMN_TIME_PX: f32 = 84.0;
pub const FLOW_RUN_COLUMN_FLEX_MIN_PX: f32 = 96.0;
pub const MODAL_SCRIM: Tint = tint(0x000000, 55);

pub const CANVAS_EDGE_WIDTH_PX: f32 = 1.5;
pub const CANVAS_EDGE_OPACITY: f32 = 0.6;
pub const CANVAS_WHEEL_LINE_PX: f32 = 16.0;
pub const CANVAS_WHEEL_ZOOM_PER_PX: f32 = 0.01;
pub const CANVAS_TITLE_MAX_LINES: usize = 2;
pub const CANVAS_TITLE_LINE_PX: f32 = 18.0;
pub const CANVAS_META_LINE_PX: f32 = 16.0;
pub const CANVAS_CARD_BORDER_PX: f32 = 1.0;
pub const CANVAS_RESIZE_HANDLE_PX: f32 = 8.0;
pub const CANVAS_SKELETON_CARD_WIDTH_PX: f32 = 240.0;
pub const CANVAS_SKELETON_CARD_HEIGHT_PX: f32 = 72.0;
pub const CANVAS_SKELETON_CARDS: [(f32, f32); 4] =
    [(0.0, 0.0), (56.0, 96.0), (56.0, 192.0), (112.0, 288.0)];
pub const CANVAS_SKELETON_TRUNKS: [(f32, f32, f32); 2] =
    [(28.0, 72.0, 156.0), (84.0, 168.0, 156.0)];
pub const CANVAS_PROGRESS_HEIGHT_PX: f32 = 3.0;
pub const CANVAS_ZOOM_LABEL_WIDTH_PX: f32 = 48.0;
pub const CANVAS_MINIMAP_NODE_OPACITY: f32 = 0.7;
pub const CANVAS_MINIMAP_LANE_OPACITY: f32 = 0.25;
pub const CANVAS_LABEL_CHAR_PX: f32 = 5.6;
pub const CANVAS_LABEL_HEIGHT_PX: f32 = 14.0;
pub const PICTURE_MAX_PIXELS: u64 = 8192 * 8192;
pub const EXCALIDRAW_MAX_ELEMENTS: usize = 5_000;
pub const EXCALIDRAW_MAX_POINTS: usize = 100_000;
pub const EXCALIDRAW_MAX_TEXT_BYTES: usize = 50_000;
pub const EXCALIDRAW_MAX_TEXT_LINES: usize = 5_000;
pub const EXCALIDRAW_EDGE_COST_PX: f64 = 8.0;
pub const EXCALIDRAW_MAX_DASHES: f64 = 20_000.0;
pub const EXCALIDRAW_MAX_OVERDRAW: f64 = 64.0;
pub const EXCALIDRAW_MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const EXCALIDRAW_MAX_IMAGE_PIXELS: u64 = 16_000_000;
pub const EXCALIDRAW_MAX_COORDINATE: f64 = 1_000_000.0;
pub const EXCALIDRAW_MAX_STROKE_PX: f64 = 128.0;
pub const EXCALIDRAW_MAX_FONT_PX: f64 = 2_048.0;
pub const EXCALIDRAW_MAX_LINE_HEIGHT: f64 = 10.0;
pub const EXCALIDRAW_MAX_SIDE_PX: f64 = 2_048.0;
pub const EXCALIDRAW_MARGIN_PX: f64 = 16.0;
pub const EXCALIDRAW_ARROWHEAD_PX: f64 = 20.0;
pub const EXCALIDRAW_ARROWHEAD_RADIANS: f64 = 0.4;
pub const EXCALIDRAW_CORNER_SHARE: f64 = 0.25;
pub const EXCALIDRAW_CORNER_MAX_PX: f64 = 32.0;
pub const EXCALIDRAW_CLOSED_GAP_PX: f64 = 8.0;
pub const EXCALIDRAW_BASELINE_SHARE: f64 = 0.35;
pub const EXCALIDRAW_DASH_PX: f64 = 8.0;
pub const EXCALIDRAW_DASH_GAP_PX: f64 = 8.0;
pub const EXCALIDRAW_DOT_PX: f64 = 1.5;
pub const EXCALIDRAW_DOT_GAP_PX: f64 = 6.0;
pub const EXCALIDRAW_FRAME_NAME_PX: f64 = 14.0;
pub const EXCALIDRAW_FRAME_INK: &str = "#777777";
pub const DIAGRAM_MAX_NODES: usize = 64;
pub const DIAGRAM_MAX_EDGES: usize = 128;
pub const DIAGRAM_MAX_GROUPS: usize = 32;
pub const DIAGRAM_GROUP_PAD_PX: f32 = 8.0;
pub const DIAGRAM_DIAMOND_TEXT_WIDTH: f32 = 0.6;
pub const DIAGRAM_DIAMOND_TEXT_HEIGHT: f32 = 0.4;
pub const DIAGRAM_BAR_LENGTH_PX: f32 = 64.0;
pub const DIAGRAM_BAR_THICKNESS_PX: f32 = 6.0;
pub const DIAGRAM_WRAP_CHARS: usize = 48;
pub const DIAGRAM_INK_ON_LIGHT: u32 = 0x1b1f24;
pub const DIAGRAM_INK_ON_DARK: u32 = 0xf6f8fa;
pub const DIAGRAM_CHAR_WIDTH_PX: f32 = 7.0;
pub const DIAGRAM_NODE_PAD_PX: f32 = 12.0;
pub const DIAGRAM_NODE_HEIGHT_PX: f32 = 32.0;
pub const DIAGRAM_NODE_GAP_PX: f32 = 28.0;
pub const DIAGRAM_RANK_GAP_PX: f32 = 20.0;
pub const DIAGRAM_EDGE_LANE_PX: f32 = 8.0;
pub const DIAGRAM_MIN_PORT_GAP_PX: f32 = 10.0;
pub const DIAGRAM_LABEL_PAD_PX: f32 = 6.0;
pub const DIAGRAM_LABEL_HEIGHT_PX: f32 = 20.0;
pub const DIAGRAM_ORDER_SWEEPS: usize = 4;
pub const DIAGRAM_PLACE_PASSES: usize = 2;
pub const DIAGRAM_RANK_STEP: usize = 2;
pub const MODAL_SHELL_PRIORITY: usize = 1;
pub const DIAGRAM_EXPAND_ICON_INSET_PX: f32 = 4.0;
pub const DIAGRAM_MARGIN_PX: f32 = 12.0;
pub const DIAGRAM_MAX_SOURCE_BYTES: usize = 16_384;
pub const DIAGRAM_MAX_LABEL_CHARS: usize = 480;
pub const DIAGRAM_DASH_PX: f32 = 6.0;
pub const DIAGRAM_DASH_GAP_PX: f32 = 4.0;
pub const SEQUENCE_MAX_PARTICIPANTS: usize = 16;
pub const SEQUENCE_MAX_STROKE_SEGMENTS: usize = 2048;
pub const SEQUENCE_MAX_EVENTS: usize = 128;
pub const SEQUENCE_ROW_PX: f32 = 44.0;
pub const SEQUENCE_COLUMN_GAP_PX: f32 = 24.0;
pub const SEQUENCE_LABEL_RISE_PX: f32 = 20.0;
pub const SEQUENCE_NOTE_GAP_PX: f32 = 12.0;
pub const SEQUENCE_CROSS_ARM_PX: f32 = 4.0;
pub const PIE_MAX_SLICES: usize = 32;
pub const PIE_BAR_MAX_WIDTH_PX: f32 = 360.0;
pub const PIE_BAR_MIN_WIDTH_PX: f32 = 4.0;
pub const GANTT_DAY_PX: f32 = 16.0;
pub const GANTT_MAX_WIDTH_PX: f32 = 640.0;
pub const GANTT_MIN_BAR_PX: f32 = 6.0;
pub const CLASS_MAX_MEMBERS: usize = 256;
pub const SEQUENCE_FRAME_INSET_PX: f32 = 10.0;
pub const SEQUENCE_ACTIVATION_WIDTH_PX: f32 = 10.0;
pub const SEQUENCE_ACTIVATION_PAD_PX: f32 = 8.0;
pub const SEQUENCE_TITLE_PX: f32 = 28.0;
pub const DIAGRAM_SELF_LOOP_PX: f32 = 20.0;
pub const SEQUENCE_SELF_MESSAGE_DROP_PX: f32 = 12.0;
pub const CANVAS_ARROW_LENGTH_PX: f32 = 9.0;
pub const CANVAS_ARROW_HALF_WIDTH_PX: f32 = 4.5;
pub const FLOW_NODE_WIDTH_PX: f32 = workspace_runtime::flows::FLOW_NODE_WIDTH as f32;
pub const FLOW_NODE_KIND_ROW_PX: f32 = 18.0;
pub const FLOW_NODE_LABEL_ROW_PX: f32 = 20.0;
pub const FLOW_NODE_META_ROW_PX: f32 = 16.0;
pub const FLOW_NODE_ACCENT_BAR_PX: f32 = 4.0;
pub const FLOW_PORT_HEIGHT_PX: f32 = 16.0;
pub const FLOW_PORT_OVERLAP_PX: f32 = 6.0;
pub const FLOW_PORT_HANDLE_PX: f32 = 8.0;
pub const FLOW_PORT_HIT_PX: f32 = 16.0;
pub const FLOW_GRID_PX: f32 = 16.0;
pub const FLOW_COPY_OFFSET_PX: f32 = 2.0 * FLOW_GRID_PX;
pub const FLOW_YAML_HEIGHT_PX: f32 = 420.0;

pub const AGENT_RUN_ROW_HEIGHT_PX: f32 = 52.0;
pub const AGENT_RUN_LINE_PX: f32 = 4.0;
pub const AGENT_RUN_HEADER_LINES: usize = (TABLE_HEADER_H_PX / AGENT_RUN_LINE_PX) as usize;
pub const AGENT_RUN_ROW_LINES: usize = (AGENT_RUN_ROW_HEIGHT_PX / AGENT_RUN_LINE_PX) as usize;
const _: () = assert!(
    AGENT_RUN_HEADER_LINES as f32 * AGENT_RUN_LINE_PX == TABLE_HEADER_H_PX
        && AGENT_RUN_ROW_LINES as f32 * AGENT_RUN_LINE_PX == AGENT_RUN_ROW_HEIGHT_PX
);
pub const AGENT_RUN_CLOCK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
pub const AGENT_RUN_CHANGE_SETTLE: std::time::Duration = std::time::Duration::from_millis(250);
pub const DEPENDENCY_COLUMN_MANIFEST_PX: f32 = 220.0;
pub const DEPENDENCY_COLUMN_VERSION_PX: f32 = 72.0;
pub const DEPENDENCY_COLUMN_UPDATE_PX: f32 = 72.0;
pub const DEPENDENCY_COLUMN_VERSIONS_PX: f32 = 168.0;
pub const DEPENDENCY_COLUMN_CHANGE_PX: f32 = 120.0;
pub const DEPENDENCY_COLUMN_ADVISORIES_PX: f32 = 112.0;
pub const DEPENDENCY_COLUMN_AGE_PX: f32 = 88.0;
pub const DEPENDENCY_COLUMN_STATUS_PX: f32 = 224.0;
pub const DEPENDENCY_TREE_STATUS_COMPACT_PX: f32 = 112.0;
pub const DEPENDENCY_DETAIL_KEY_PX: f32 = 56.0;
pub const DEPENDENCY_PILL_BACKGROUND_PERCENT: u32 = 14;
pub const DEPENDENCY_PILL_BORDER_PERCENT: u32 = 38;
pub const QUIET_PILL_BACKGROUND_PERCENT: u32 = 0;
pub const DEPENDENCY_CHIP_BACKGROUND_PERCENT: u32 = 10;
pub const DEPENDENCY_CHIP_BORDER_PERCENT: u32 = 40;
pub const DEPENDENCY_DOT_HOLLOW_BORDER_PX: f32 = 1.5;
pub const DEPENDENCY_DOT_PX: f32 = 6.0;
pub const DEPENDENCY_PILL_HEIGHT_PX: f32 = 18.0;
pub const DEPENDENCY_MAJOR_FILL_PERCENT: u32 = 10;
pub const DEPENDENCY_TITLE_TEXT_PX: f32 = 16.0;
pub const DEPENDENCY_DETAIL_PADDING_BOTTOM_PX: f32 = 20.0;
pub const DEPENDENCY_FACET_CHIP_HEIGHT_PX: f32 = 24.0;
pub const DEPENDENCY_FACET_SELECTED_BACKGROUND_PERCENT: u32 = 16;
pub const DEPENDENCY_FACET_SELECTED_BORDER_PERCENT: u32 = 40;
pub const AGENT_TOOLING_SAVED_HEIGHT_PX: f32 = 200.0;
pub const AGENT_USAGE_DAYS: usize = 14;
pub const AGENT_USAGE_BARS_MIN_RUNS: u64 = 6;
pub const AGENT_USAGE_BARS_HEIGHT_PX: f32 = 56.0;
pub const AGENT_REASON_MAX_CHARS: usize = 300;
pub const AGENT_PAGE_FACTS_WIDTH_PX: f32 = 340.0;
pub const AGENT_PAGE_STREAM_MAX_WIDTH_PX: f32 = 1000.0;
pub const AGENT_PAGE_TIME_COLUMN_PX: f32 = 112.0;
pub const AGENT_PAGE_EXCERPT_LINES: usize = 6;
pub const AGENT_ACTIVITY_MAX_ENTRIES: usize = 8;
pub const AGENT_CHANGES_LISTED_FILES: usize = 40;
pub const AGENT_PAGE_EXCERPT_ROW_PX: f32 = 18.0;
pub const AGENT_LOG_TABS_WIDTH_PX: f32 = 240.0;
pub const AGENT_WINDOW_WIDTH_PX: f32 = 720.0;
pub const AGENT_WINDOW_HEIGHT_PX: f32 = 520.0;
pub const AGENT_WIDE_WINDOW_WIDTH_PX: f32 = 1100.0;
pub const AGENT_WIDE_WINDOW_HEIGHT_PX: f32 = 700.0;
pub const AGENT_TABLE_COLUMN_PX: f32 = 108.0;
pub const AGENT_TABLE_NAME_COLUMN_PX: f32 = 200.0;

pub trait ThemeStyle: Styled + Sized {
    fn type_primary(self) -> Self {
        self.text_size(px(sized(TYPE_ROW_PRIMARY_PX)))
    }

    fn type_secondary(self) -> Self {
        self.text_size(px(sized(TYPE_ROW_SECONDARY_PX)))
    }

    fn radius_sm(self) -> Self {
        self.rounded(px(RADIUS_SM_PX))
    }

    fn radius_md(self) -> Self {
        self.rounded(px(RADIUS_MD_PX))
    }
}

impl<T: Styled + Sized> ThemeStyle for T {}

pub const PULL_REQUEST_SYNC_CONCURRENCY: std::num::NonZeroUsize =
    std::num::NonZeroUsize::MIN.saturating_add(3);

pub const DEPENDENCY_TREE_ROWS_MAX: usize = 400;
pub const DEPENDENCY_TREE_GUIDE_PX: f32 = 18.0;
pub const DEPENDENCY_TREE_CHILDREN_SHOWN: usize = 3;
pub const DEPENDENCY_EXPLORE_USAGES_SHOWN: usize = 25;
pub const DEPENDENCY_BUMP_DIFF_LINES_MAX: usize = 12;

pub const ISSUE_PROPERTY_LABEL_FRACTION: f32 = 0.42;

pub const CANVAS_GRID_MAX_STEPS: usize = 512;

pub const REWRITE_WARNING_HEIGHT_PX: f32 = 108.0;
pub const REWRITE_WARNING_LINE_HEIGHT_PX: f32 = 20.0;
pub const REWORD_MESSAGE_FIELD_HEIGHT_PX: f32 = REWRITE_WARNING_LINE_HEIGHT_PX * 5.0;
pub const COMPOSER_AMEND_NOTE_LINES: usize = 5;
pub const REBASE_FOOTER_HEIGHT_PX: f32 = 28.0;
pub const REBASE_MODAL_HEIGHT_PX: f32 = 640.0;

pub const REJECTED_PUSH_TEXT_HEIGHT_PX: f32 = 60.0;
pub const REJECTED_PUSH_WIDTH_PX: f32 = 760.0;
pub const REJECTED_PUSH_HEIGHT_PX: f32 = 480.0;

pub const BISECT_PREVIEW_HEIGHT_PX: f32 = 600.0;
pub const BISECT_PATHS_HEIGHT_PX: f32 = 72.0;
pub const BISECT_PREVIEW_INFO_HEIGHT_PX: f32 = 140.0;
pub const BISECT_RESULT_HEIGHT_PX: f32 = 560.0;
pub const BISECT_RESULT_LIST_HEIGHT_PX: f32 = 160.0;
pub const BISECT_RESULT_TALL_LIST_HEIGHT_PX: f32 = 280.0;
pub const BISECT_RESULT_VERDICT_WIDTH_PX: f32 = 64.0;
pub const BISECT_RESULT_PR_HEIGHT_PX: f32 = 32.0;
pub const BISECT_RUN_HEIGHT_PX: f32 = 520.0;
pub const BISECT_RUN_OUTPUT_HEIGHT_PX: f32 = 160.0;
pub const BISECT_RUN_DEFAULT_TIMEOUT_SECS: u64 = 60;
pub const REJECTED_PUSH_ACTIONS_HEIGHT_PX: f32 = 48.0;

pub const UNDO_MODAL_HEIGHT_PX: f32 = 360.0;
pub const UNDO_REMOTE_NOTE_HEIGHT_PX: f32 = 96.0;

pub const PR_PREVIEW_MODAL_WIDTH_PX: f32 = 880.0;
pub const PR_PREVIEW_MODAL_HEIGHT_PX: f32 = 640.0;

pub const LFS_CONSENT_WIDTH_PX: f32 = 600.0;
pub const LFS_CONSENT_HEIGHT_PX: f32 = 320.0;

pub const CI_ROW_HEIGHT_PX: f32 = 44.0;
pub const CI_LIST_WIDTH_PX: f32 = 420.0;
pub const CI_STATE_COLUMN_WIDTH_PX: f32 = 84.0;
pub const CI_FILTER_WIDTH_PX: f32 = 180.0;
pub const CI_JOB_WIDTH_PX: f32 = 220.0;
pub const CI_JOB_HEIGHT_PX: f32 = 96.0;
pub const CI_JOB_GAP_X_PX: f32 = 72.0;
pub const CI_JOB_GAP_Y_PX: f32 = 16.0;
pub const CI_JOB_DETAIL_HEIGHT_PX: f32 = 180.0;
pub const CI_DIALOG_WIDTH_PX: f32 = 560.0;
pub const CI_DIALOG_HEIGHT_PX: f32 = 520.0;
pub const CI_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);
pub const CI_AWAIT_POLLS: u32 = 6;

pub const TERMINAL_TAB_HEIGHT_PX: f32 = 32.0;
pub const TERMINAL_TAB_MIN_WIDTH_PX: f32 = 96.0;
pub const TERMINAL_TAB_MAX_WIDTH_PX: f32 = 200.0;
pub const TERMINAL_SEARCH_COUNT_WIDTH_PX: f32 = 88.0;
pub const TERMINAL_END_MESSAGE_HEIGHT_PX: f32 = 40.0;
pub const TERMINAL_PASTE_MODAL_HEIGHT_PX: f32 = 360.0;
pub const TERMINAL_PASTE_LINE_HEIGHT_PX: f32 = 20.0;
pub const TERMINAL_CURSOR_BEAM_WIDTH_PX: f32 = 2.0;
pub const TERMINAL_CURSOR_UNDERLINE_HEIGHT_PX: f32 = 2.0;
pub const TERMINAL_DIM_TEXT_OPACITY: f32 = 0.7;
pub const TERMINAL_LINE_HEIGHT_FACTOR: f32 = 1.35;

pub const TERMINAL_PANEL_MIN_PX: f32 = 120.0;
pub const TERMINAL_PANEL_MAX_PX: f32 = 900.0;
pub const TERMINAL_PANEL_DEFAULT_PX: f32 = 280.0;
pub const TERMINAL_PANEL_MAX_STAGE_FRACTION: f32 = 0.6;
pub const TERMINAL_MAX_WHEEL_REPORTS: u32 = 16;
pub const TERMINAL_ENDED_AT_ONCE_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);
pub const TERMINAL_WATCH_POLL: std::time::Duration = std::time::Duration::from_millis(200);
pub const TERMINAL_INITIAL_COLUMNS: u16 = 80;
pub const TERMINAL_INITIAL_ROWS: u16 = 24;
pub const TERMINAL_INITIAL_CELL_WIDTH_PX: u16 = 8;
pub const TERMINAL_INITIAL_CELL_HEIGHT_PX: u16 = 18;
pub const TERMINAL_FOOTER_BUTTON_WIDTH_PX: f32 = 128.0;
