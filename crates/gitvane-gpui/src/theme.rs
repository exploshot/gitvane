use std::cell::Cell;

use gpui::{App, BoxShadow, FontFeatures, Rgba, WindowAppearance, point, px, rgb, rgba};
use shared_types::durable::{
    AppearanceAccent, AppearanceSettings, AppearanceTheme, DEFAULT_UI_FONT_SIZE_PX,
    GraphHoverLineage, SurfaceDensity,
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
    pub ref_teal: Tint,
    pub ref_teal_edge: Tint,
    pub ref_blue: Tint,
    pub ref_blue_edge: Tint,
    pub ref_pink: Tint,
    pub ref_pink_edge: Tint,
    pub ref_accent: Tint,
    pub ref_accent_edge: Tint,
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
const REF_ACCENT_PERCENT: u32 = 16;
const REF_ACCENT_EDGE_PERCENT: u32 = 35;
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
const DARK_AMBER: u32 = 0xd6a032;
const DARK_BLUE: u32 = 0x4c8dff;
const LIGHT_GREEN: u32 = 0x218739;
const LIGHT_RED: u32 = 0xc9362b;
const LIGHT_BLUE: u32 = 0x2367c9;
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
    warning: DARK_AMBER,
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
    ref_teal: tint(0x2dd4bf, 16),
    ref_teal_edge: tint(0x2dd4bf, 40),
    ref_blue: tint(DARK_BLUE, 14),
    ref_blue_edge: tint(DARK_BLUE, 35),
    ref_pink: tint(0xf472b6, 14),
    ref_pink_edge: tint(0xf472b6, 35),
    ref_accent: tint(DARK_VIOLET.color, REF_ACCENT_PERCENT),
    ref_accent_edge: tint(DARK_VIOLET.color, REF_ACCENT_EDGE_PERCENT),
    passed_bg: tint(DARK_GREEN, PILL_TINT_PERCENT),
    running_bg: tint(DARK_AMBER, PILL_TINT_PERCENT),
    failed_bg: tint(DARK_RED, PILL_TINT_PERCENT),
    accent: DARK_VIOLET.color,
    accent_bg: DARK_VIOLET.background,
    found_bg: tint(DARK_AMBER, FOUND_ROW_TINT_PERCENT),
    range_bg: tint(DARK_VIOLET.color, RANGE_TINT_PERCENT),
    ansi_red: DARK_ANSI_RED,
    ansi_green: 0x56d364,
    ansi_yellow: DARK_AMBER,
    ansi_blue: 0x79c0ff,
    ansi_magenta: 0xd2a8ff,
    ansi_cyan: 0x56d4dd,
    ansi_white: 0xe6edf3,
    ansi_dim: 0x6b7483,
    danger_soft: tint(DARK_ANSI_RED, LOG_DANGER_SOFT_DARK_PERCENT),
    warning_soft: tint(DARK_AMBER, LOG_WARNING_SOFT_DARK_PERCENT),
    row_divider: tint(0x1a1e27, ROW_DIVIDER_PERCENT),
    density: SurfaceDensity::Comfortable,
    hover_lineage: GraphHoverLineage::Ancestors,
    row_padding_y_px: ROW_PADDING_COMFORTABLE_PX,
    status_bar_padding_x_px: STATUS_BAR_PADDING_X_COMFORTABLE_PX,
    font_size_px: DEFAULT_UI_FONT_SIZE_PX as f32,
    rem_size_px: BASE_REM_PX,
};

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
    ref_teal: tint(0x087f73, 12),
    ref_teal_edge: tint(0x087f73, 30),
    ref_blue: tint(LIGHT_BLUE, 10),
    ref_blue_edge: tint(LIGHT_BLUE, 30),
    ref_pink: tint(0xc13e83, 10),
    ref_pink_edge: tint(0xc13e83, 30),
    ref_accent: tint(LIGHT_VIOLET.color, REF_ACCENT_PERCENT),
    ref_accent_edge: tint(LIGHT_VIOLET.color, REF_ACCENT_EDGE_PERCENT),
    passed_bg: tint(LIGHT_SUCCESS_TEXT, PILL_TINT_PERCENT),
    running_bg: tint(LIGHT_WARNING_TEXT, PILL_TINT_PERCENT),
    failed_bg: tint(LIGHT_DANGER_TEXT, LIGHT_FAILED_TINT_PERCENT),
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
        ref_accent: tint(tone.color, REF_ACCENT_PERCENT),
        ref_accent_edge: tint(tone.color, REF_ACCENT_EDGE_PERCENT),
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
        row_padding_y_px: row_padding(appearance.density),
        status_bar_padding_x_px: status_bar_padding(appearance.density),
        font_size_px: f32::from(appearance.font_size_px),
        rem_size_px: BASE_REM_PX * f32::from(appearance.scale_percent) / PERCENT as f32,
        ..with_accent(base, appearance.accent)
    }
}

thread_local! {
    static CURRENT: Cell<Palette> = const { Cell::new(DARK) };
}

pub fn palette() -> Palette {
    CURRENT.with(Cell::get)
}

pub fn query_invalid_color() -> u32 {
    palette().danger
}

pub fn apply(appearance: &AppearanceSettings, cx: &mut App) {
    let system_dark =
        matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    let resolved = resolve(appearance, system_dark);
    CURRENT.with(|current| current.set(resolved));
    crate::theme_bridge::sync(&resolved, cx);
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

pub const SPACE_1_PX: f32 = 4.0;
pub const SPACE_2_PX: f32 = 8.0;
pub const SPACE_3_PX: f32 = 12.0;
pub const RADIUS_SM_PX: f32 = 4.0;
pub const RADIUS_MD_PX: f32 = 6.0;
pub const RADIUS_LG_PX: f32 = 10.0;
pub const RADIUS_FULL_PX: f32 = 999.0;
pub const CONTROL_H_SM_PX: f32 = 24.0;
pub const CONTROL_H_PX: f32 = 28.0;
pub const CONTROL_H_LG_PX: f32 = 32.0;
pub const CONTROL_PAD_X_PX: f32 = SPACE_3_PX;
pub const CONTROL_PAD_X_SM_PX: f32 = SPACE_2_PX;
pub const ICON_SM_PX: f32 = 12.0;
pub const ICON_MD_PX: f32 = 14.0;
pub const ICON_LG_PX: f32 = 16.0;
pub const ICON_XL_PX: f32 = 20.0;
pub const ICON_EMPTY_PX: f32 = 32.0;
pub const TYPE_TITLE_PX: f32 = 14.0;
pub const TYPE_CAPTION_PX: f32 = 11.0;
pub const TYPE_ROW_PRIMARY_PX: f32 = 13.0;
pub const TYPE_ROW_SECONDARY_PX: f32 = 12.0;
pub const TYPE_META_PX: f32 = 11.0;
pub const TYPE_BADGE_PX: f32 = 11.0;
pub const TYPE_BODY_LINE: f32 = 1.55;
pub const TYPE_MONO_PX: f32 = 12.0;
pub const TYPE_MONO_META_PX: f32 = 11.0;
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
pub const REF_NEUTRAL_FILL_PERCENT: u32 = 10;
pub const REF_NEUTRAL_EDGE_PERCENT: u32 = 28;
pub const SPLIT_HIT_PX: f32 = 8.0;
pub const SPLIT_LINE_PX: f32 = 1.0;
pub const SPLIT_LINE_ACTIVE_PX: f32 = 2.0;
pub const PAGE_MAX_FORM_PX: f32 = 760.0;
pub const PANEL_HEADER_H_PX: f32 = 28.0;
pub const PANEL_PAD_PX: f32 = SPACE_2_PX;
pub const PANEL_TITLE_TEXT_PX: f32 = TYPE_ROW_SECONDARY_PX;
pub const TOOLTIP_OPEN_MS: u64 = 300;
pub const TOOLTIP_WARM_MS: u64 = 300;
pub const HOVERCARD_OPEN_MS: u64 = 500;
pub const HOVERCARD_CLOSE_MS: u64 = 300;
pub const HOVERCARD_SAFE_CLOSE_MS: u64 = 700;
pub const HOVERCARD_SAFE_HEIGHT_PX: f32 = 320.0;
pub const HOVERCARD_OFFSET_X_PX: f32 = 12.0;
pub const HOVERCARD_OFFSET_Y_PX: f32 = 16.0;

pub const RAIL_WIDTH_PX: f32 = PANE_RAIL_PX;
pub const TITLEBAR_HEIGHT_PX: f32 = 52.0;
pub const TITLEBAR_INSET_PX: f32 = if cfg!(target_os = "macos") { 72.0 } else { 12.0 };
pub const TOPBAR_PADDING_X_PX: f32 = 16.0;
pub const TOPBAR_GAP_PX: f32 = 10.0;
pub const NAV_GAP_PX: f32 = 2.0;
pub const CHROME_BUTTON_PX: f32 = CONTROL_H_LG_PX;
pub const CHROME_RADIUS_PX: f32 = RADIUS_MD_PX;
pub const TAB_GAP_PX: f32 = 8.0;
pub const TAB_LABEL_MIN_WIDTH_PX: f32 = 80.0;
pub const TAB_MIN_WIDTH_PX: f32 = 72.0;
pub const TAB_LABEL_COLLAPSE_WIDTH_PX: f32 = 112.0;
pub const TAB_PILLS_COLLAPSE_WIDTH_PX: f32 = 208.0;
pub const TAB_EDGE_SCROLL_PX: f32 = 28.0;
pub const TAB_EDGE_SCROLL_STEP_PX: f32 = 8.0;
pub const TAB_MAX_WIDTH_PX: f32 = 238.0;
pub const TAB_TEXT_PX: f32 = 12.0;
pub const REVEAL_HIDDEN_OPACITY: f32 = 0.0;
pub const REVEAL_VISIBLE_OPACITY: f32 = 1.0;
pub const TAB_CLOSE_PX: f32 = CONTROL_H_SM_PX;
pub const TAB_STATUS_GAP_PX: f32 = 6.0;
pub const SPLIT_CHEVRON_WIDTH_PX: f32 = 30.0;
pub const TAB_MENU_WIDTH_PX: f32 = 238.0;
pub const TAB_REMOTE_WIDTH_PX: f32 = 280.0;
pub const TAB_REMOTE_STATUS_MAX_WIDTH_PX: f32 = 96.0;
pub const REMOTE_LOCATION_MAX_WIDTH_PX: f32 = 240.0;
pub const WINDOW_CONTROL_WIDTH_PX: f32 = 36.0;
pub const WINDOW_CONTROL_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const WINDOW_CONTROL_OUTLINE_PX: f32 = 1.0;
pub const WINDOW_RESIZE_EDGE_PX: f32 = 6.0;
pub const WINDOW_RESIZE_CORNER_PX: f32 = 12.0;
pub const SOURCE_MENU_WIDTH_PX: f32 = 258.0;
pub const ACCOUNT_MENU_WIDTH_PX: f32 = 210.0;
pub const ACCOUNT_AVATAR_PX: f32 = 28.0;
pub const SEARCH_TRIGGER_WIDTH_PX: f32 = 220.0;

pub const SOURCE_DIALOG_WIDTH_PX: f32 = 392.0;
pub const FEEDBACK_DIALOG_WIDTH_PX: f32 = 520.0;
pub const FEEDBACK_DESCRIPTION_MIN_HEIGHT_PX: f32 = 96.0;
pub const LOG_ROW_PX: f32 = 16.0;
pub const CHECK_LOG_ROW_PX: f32 = 20.0;
pub const CHECK_LOG_MODAL_WIDTH_PX: f32 = 1100.0;
pub const CHECK_LOG_MODAL_HEIGHT_PX: f32 = 720.0;
pub const CHECK_LOG_NUMBER_WIDTH_PX: f32 = 56.0;
pub const CHECK_LOG_TIMESTAMP_WIDTH_PX: f32 = 104.0;
pub const CHECK_LOG_RULE_WIDTH_PX: f32 = 2.0;
pub const CHECK_LOG_GROUP_INDENT_PX: f32 = 16.0;
pub const CHECK_LOG_FOOTER_TEXT_PX: f32 = 11.0;
pub const CHECK_LOG_FIND_WIDTH_PX: f32 = 240.0;
pub const WORKTREES_MODAL_WIDTH_PX: f32 = 1100.0;
pub const WORKTREES_MODAL_HEIGHT_PX: f32 = 720.0;
pub const WORKTREES_ROW_HEIGHT_PX: f32 = 32.0;
pub const SUBMODULE_MODAL_WIDTH_PX: f32 = 860.0;
pub const SUBMODULE_MODAL_HEIGHT_PX: f32 = 640.0;
pub const SUBMODULE_ROW_HEIGHT_PX: f32 = 32.0;
pub const SUBMODULE_ROW_AUTHOR_WIDTH_PX: f32 = 140.0;
pub const SUBMODULE_ROW_WHEN_WIDTH_PX: f32 = 56.0;
pub const SUBMODULE_ROW_SHA_WIDTH_PX: f32 = 64.0;
pub const WORKTREES_PATH_MAX_CHARS: usize = 48;
pub const WORKTREES_BRANCH_WIDTH_PX: f32 = 180.0;
pub const WORKTREES_NAME_WIDTH_PX: f32 = 200.0;
pub const WORKTREES_MARK_WIDTH_PX: f32 = 12.0;
pub const WORKTREES_CHANGES_WIDTH_PX: f32 = 90.0;
pub const CHECK_LOG_OUTLINE_WIDTH_PX: f32 = 220.0;
pub const CHECK_LOG_LIST_FALLBACK_PX: f32 = CHECK_LOG_MODAL_WIDTH_PX - CHECK_LOG_OUTLINE_WIDTH_PX;
pub const CHECK_LOG_LINE_MAX_CHARS: usize = 2000;
pub const MONO_ADVANCE_EM: f32 = 0.61;
pub const HSCROLL_END_PAD_PX: f32 = 16.0;
pub const HSCROLLBAR_HEIGHT_PX: f32 = 6.0;
pub const HSCROLLBAR_MIN_THUMB_PX: f32 = 24.0;
pub const CHECK_LOG_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
pub const FEEDBACK_LOG_VIEWPORT_PX: f32 = 128.0;
pub const SOURCE_LIST_MAX_HEIGHT_PX: f32 = 220.0;
pub const SOURCE_LIST_MAX_ROWS: usize = 200;
pub const STASH_FILES_WIDTH_PX: f32 = 280.0;
pub const REMOTE_COMPLETION_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const MENU_GAP_PX: f32 = 4.0;
pub const TRAFFIC_LIGHT_X_PX: f32 = 10.0;
pub const TRAFFIC_LIGHT_Y_PX: f32 = 24.0;
pub const DASHBOARD_PADDING_PX: f32 = 16.0;
pub const DASHBOARD_GAP_PX: f32 = 16.0;
pub const GRID_GAP_PX: f32 = 20.0;
pub const PANEL_PADDING_X_PX: f32 = 16.0;
pub const DEPENDENCY_DETAIL_WIDTH_PX: f32 = 420.0;
pub const DEPENDENCY_ROW_HEIGHT_PX: f32 = ROW_H_PX;
pub const DEPENDENCY_SIDEBAR_WIDTH_PX: f32 = 240.0;
pub const MENU_WIDTH_PX: f32 = 200.0;
pub const PR_QUERY_SUGGESTIONS_WIDTH_PX: f32 = 440.0;
pub const PR_QUERY_SUGGESTION_AVATAR_PX: f32 = 16.0;
pub const PR_QUERY_HINT_GAP_PX: f32 = 6.0;
pub const PR_QUERY_HINT_PADDING_X_PX: f32 = 10.0;
pub const PR_QUERY_HINT_PADDING_Y_PX: f32 = 4.0;
pub const SETTINGS_ASIDE_WIDTH_PX: f32 = PANE_NAV_DEFAULT_PX;
pub const TOAST_WIDTH_PX: f32 = 384.0;
pub const TOAST_VIEWPORT_MARGIN_PX: f32 = 32.0;
pub const TOAST_RIGHT_OFFSET_PX: f32 = 16.0;
pub const TOAST_STATUS_BAR_GAP_PX: f32 = 16.0;
pub const MESSAGE_HEADLINE_MAX_LINES: usize = 3;
pub const TOAST_DETAILS_MAX_HEIGHT_RATIO: f32 = 0.4;
pub const TOAST_GAP_PX: f32 = 8.0;
pub const TOAST_PADDING_PX: f32 = 12.0;
pub const TOAST_RADIUS_PX: f32 = RADIUS_MD_PX;
pub const TOAST_TEXT_PX: f32 = TYPE_ROW_PRIMARY_PX;
pub const TOAST_DETAILS_TOGGLE_GAP_PX: f32 = 4.0;
pub const TOAST_BOTTOM_OFFSET_PX: f32 = STATUS_BAR_HEIGHT_PX + TOAST_STATUS_BAR_GAP_PX;
pub const TOAST_SUCCESS_DURATION: std::time::Duration = std::time::Duration::from_millis(5000);
pub const TOAST_NOTICE_DURATION: std::time::Duration = std::time::Duration::from_millis(5000);
pub const TOAST_ERROR_DURATION: std::time::Duration = std::time::Duration::from_millis(10_000);
pub const TOAST_QUEUE_LIMIT: usize = 20;
pub const TOAST_VISIBLE_LIMIT: usize = 3;
pub const MESSAGE_GROUP_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);
pub const MESSAGE_LIMIT: usize = 100;
pub const MESSAGE_PANEL_PADDING_PX: f32 = 8.0;
pub const MESSAGE_VIEWPORT_MARGIN_PX: f32 = 12.0;
pub const MESSAGE_HEADER_PADDING_X_PX: f32 = 4.0;
pub const MESSAGE_HEADER_PADDING_BOTTOM_PX: f32 = 6.0;
pub const MESSAGE_LIST_GAP_PX: f32 = 2.0;
pub const MESSAGE_ROW_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const MESSAGE_ROW_PADDING_X_PX: f32 = 4.0;
pub const MESSAGE_ROW_PADDING_Y_PX: f32 = 6.0;
pub const MESSAGE_ROW_GAP_PX: f32 = 4.0;
pub const MESSAGE_ROW_HEAD_GAP_PX: f32 = 6.0;
pub const MESSAGE_TEXT_PX: f32 = 12.0;
pub const MESSAGE_META_TEXT_PX: f32 = 11.0;
pub const MESSAGE_DISMISS_PX: f32 = CONTROL_H_SM_PX;
pub const MESSAGE_DISMISS_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const MESSAGE_EMPTY_PADDING_Y_PX: f32 = 12.0;
pub const MESSAGE_EMPTY_PADDING_X_PX: f32 = 14.0;
pub const MESSAGE_EMPTY_GAP_PX: f32 = 12.0;
pub const MESSAGE_EMPTY_TEXT_PX: f32 = 13.0;
pub const STATUS_PILL_HEIGHT_PX: f32 = 19.0;
pub const STATUS_PILL_PADDING_X_PX: f32 = 7.0;
pub const STATUS_PILL_TEXT_PX: f32 = TYPE_BADGE_PX;
pub const STATUS_PILL_RADIUS_PX: f32 = RADIUS_FULL_PX;
pub const SOFT_BADGE_HEIGHT_PX: f32 = 16.0;
pub const SOFT_BADGE_TEXT_PX: f32 = 10.5;
pub const SOFT_BADGE_BACKGROUND_PERCENT: u32 = 14;
pub const DISABLED_OPACITY: f32 = 0.4;
pub const COLUMN_MIN_WIDTH_PX: f32 = PANE_CENTRE_MIN_PX;
pub const STATUS_DOT_PX: f32 = 8.0;
pub const COLOR_SWATCH_PX: f32 = 22.0;
pub const COLOR_SWATCH_RING_PX: f32 = 2.0;
pub const ICON_CHIP_PX: f32 = ICON_SM_PX;
pub const ICON_TINY_PX: f32 = ICON_SM_PX;
pub const ICON_BRANCH_PX: f32 = ICON_SM_PX;
pub const ICON_STATUS_PX: f32 = ICON_MD_PX;
pub const ICON_NAV_PX: f32 = ICON_MD_PX;
pub const ICON_CONTROL_PX: f32 = ICON_MD_PX;
pub const ICON_DEFAULT_PX: f32 = ICON_LG_PX;
pub const ICON_ROW_PX: f32 = ICON_LG_PX;
pub const ICON_CARD_PX: f32 = ICON_LG_PX;
pub const ICON_UTILITY_PX: f32 = ICON_LG_PX;
pub const ICON_RAIL_PX: f32 = ICON_XL_PX;
pub const ICON_SIZE_PX: f32 = ICON_NAV_PX;
pub const EMPTY_ICON_SIZE_PX: f32 = ICON_EMPTY_PX;
pub const PANEL_BORDER_PX: f32 = 1.0;
pub const ISLAND_GAP_PX: f32 = 10.0;
pub const ISLAND_RADIUS_PX: f32 = RADIUS_LG_PX;
pub const TOOLBAR_HEIGHT_PX: f32 = CONTROL_H_LG_PX;
pub const TOOLBAR_GAP_PX: f32 = 8.0;
pub const TOOLBAR_TEXT_PX: f32 = TYPE_ROW_PRIMARY_PX;
pub const TOOLBAR_PADDING_X_PX: f32 = 8.0;
pub const TOOLBAR_DIVIDER_HEIGHT_PX: f32 = 18.0;
pub const TOOLBAR_COMPACT_BELOW_PX: f32 = 1400.0;
pub const CONTROL_BUTTON_PADDING_X_PX: f32 = CONTROL_PAD_X_SM_PX;
pub const CONTROL_BUTTON_PADDING_Y_PX: f32 = 4.0;
pub const CONTROL_BUTTON_GAP_PX: f32 = 4.0;
pub const CONTROL_BUTTON_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const FOCUS_RING_PX: f32 = 2.0;
pub const SWITCHER_LABEL_MAX_WIDTH_PX: f32 = 180.0;
pub const SPINNER_PERIOD_MS: u64 = 900;
pub const COMMAND_PANEL_WIDTH_PX: f32 = 520.0;
pub const RADIO_SIZE_PX: f32 = 14.0;
pub const RADIO_DOT_PX: f32 = 6.0;
pub const TOOLBAR_MENU_WIDTH_PX: f32 = 220.0;
pub const SURFACE_RADIUS_PX: f32 = RADIUS_MD_PX;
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
const ELEVATION_SHADOW_COLOR: u32 = 0x0000_0040;
const ELEVATION_OFFSET_Y_PX: f32 = 4.0;
const ELEVATION_BLUR_PX: f32 = 12.0;

pub fn elevation_shadow() -> BoxShadow {
    BoxShadow {
        color: rgba(ELEVATION_SHADOW_COLOR).into(),
        offset: point(px(0.0), px(ELEVATION_OFFSET_Y_PX)),
        blur_radius: px(ELEVATION_BLUR_PX),
        spread_radius: px(0.0),
        inset: false,
    }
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
pub const CELL_GAP_PX: f32 = 12.0;
pub const NAME_MIN_WIDTH_PX: f32 = 160.0;
pub const SEARCH_FIELD_MIN_WIDTH_PX: f32 = 240.0;
pub const QUEUE_COLUMN_BASIS_PX: f32 = 560.0;
pub const REPOSITORY_PATH_MAX_CHARS: usize = 40;
pub const ACTIVITY_RUN_LIMIT: usize = 5;
pub const ACTIVITY_PROGRAMME_LIMIT: usize = 5;
pub const QUEUE_ROW_ICON_PX: f32 = 28.0;
pub const STATUS_BAR_HEIGHT_PX: f32 = 28.0;
pub const STATUS_BAR_GAP_PX: f32 = 14.0;
pub const STATUS_BAR_TEXT_PX: f32 = 11.5;
pub const STATUS_BAR_SYNC_GAP_PX: f32 = 6.0;
pub const STATUS_BAR_SYNC_TEXT_PX: f32 = 11.0;
pub const PREVIEW_CARD_GAP_PX: f32 = 8.0;
pub const MESSAGE_POPOVER_WIDTH_PX: f32 = 512.0;
pub const MESSAGE_POPOVER_GAP_PX: f32 = 4.0;
pub const MONO_FONT_FAMILY: &str =
    if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };
pub const JOB_HISTORY_LIMIT: usize = 5;
pub const MESSAGE_INSIGHTS_RETRY: std::time::Duration = std::time::Duration::from_secs(1);
pub const WATCH_REFRESH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(20);
pub const WATCH_REFRESH_MAX_WAIT: std::time::Duration = std::time::Duration::from_millis(100);
pub const MESSAGE_INSIGHTS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
pub const MESSAGE_INSIGHTS_MAX_RETRIES: u32 = 30;
pub const READ_FAILURE_RETRIES: u32 = 1;
pub const READ_FAILURE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
pub const JOBS_ELAPSED_TICK: std::time::Duration = std::time::Duration::from_secs(1);
pub const RAIL_ITEM_SIZE_PX: f32 = 40.0;
pub const RAIL_PADDING_PX: f32 = 8.0;
pub const TRUSTED_ROOT_MIN_HEIGHT_PX: f32 = 72.0;
pub const PROGRESS_FULL_PERCENT: f32 = 100.0;
pub const PROGRESS_INDETERMINATE_FRACTION: f32 = 0.4;
pub const PROGRESS_TRACK_WIDTH_PX: f32 = 48.0;
pub const PROGRESS_TRACK_HEIGHT_PX: f32 = 4.0;
pub const JOBS_PANEL_WIDTH_PX: f32 = 392.0;
pub const SHORTCUTS_MODAL_WIDTH_PX: f32 = 420.0;
pub const SHORTCUTS_MODAL_MAX_HEIGHT_FRACTION: f32 = 0.9;
pub const CONFIRM_MODAL_WIDTH_PX: f32 = 420.0;
pub const AGENT_TASK_MODAL_WIDTH_PX: f32 = 560.0;
pub const CONSENT_MODAL_WIDTH_PX: f32 = 600.0;
pub const DEPENDENCY_CONFIG_MODAL_WIDTH_PX: f32 = 760.0;
pub const DEPENDENCY_CONFIG_BODY_MAX_HEIGHT_PX: f32 = 420.0;
pub const CONSENT_LABEL_WIDTH_PX: f32 = 140.0;
pub const MANAGEMENT_OVERLAY_WIDTH_PX: f32 = 520.0;
pub const HEALTH_STATUS_WIDTH_PX: f32 = 96.0;
pub const HEALTH_NUMBER_WIDTH_PX: f32 = 44.0;
pub const PALETTE_WIDTH_PX: f32 = 520.0;
pub const SETTINGS_WATCH_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);
pub const MODEL_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
pub const MODEL_LOGIN_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
pub const MODEL_MIN_CONCURRENCY: usize =
    shared_types::account_registry::DEFAULT_ACCOUNT_CONCURRENCY_CAP;
pub const MODEL_ENDPOINT_PREFIX: &str = "https://";
pub const PROFILE_WRITER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
pub const SIDEBAR_DEFAULT_WIDTH_PX: f32 = PANE_NAV_DEFAULT_PX;
pub const SIDEBAR_MIN_WIDTH_PX: f32 = PANE_NAV_MIN_PX;
pub const SIDEBAR_MAX_WIDTH_PX: f32 = PANE_NAV_MAX_PX;
pub const SIDEBAR_HEADER_HEIGHT_PX: f32 = 36.0;
pub const SIDEBAR_HEADER_GAP_PX: f32 = 4.0;
pub const SIDEBAR_HEADER_PADDING_X_PX: f32 = 5.0;
pub const SIDEBAR_NAME_TEXT_PX: f32 = TYPE_ROW_SECONDARY_PX;
pub const SIDEBAR_ACTION_PX: f32 = CONTROL_H_SM_PX;
pub const SIDEBAR_ACTION_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const SIDEBAR_BLOCK_PADDING_PX: f32 = 8.0;
pub const SIDEBAR_BLOCK_GAP_PX: f32 = 8.0;
pub const SIDEBAR_BOTTOM_PADDING_PX: f32 = 24.0;
pub const HEAD_CHIP_HEIGHT_PX: f32 = 28.0;
pub const HEAD_CHIP_RADIUS_PX: f32 = RADIUS_MD_PX;
pub const HEAD_CHIP_TEXT_PX: f32 = 11.0;
pub const HEAD_CHIP_GAP_PX: f32 = 8.0;
pub const HEAD_CHIP_PADDING_X_PX: f32 = 8.0;
pub const HEAD_CHIP_NAME_GAP_PX: f32 = 5.0;
pub const HEAD_CHIP_STATUS_GAP_PX: f32 = 4.0;
pub const HEAD_CHIP_TEAL_PERCENT: u32 = 4;
pub const SECTION_HEADER_HEIGHT_PX: f32 = TABLE_HEADER_H_PX;
pub const SECTION_HEADER_TEXT_PX: f32 = TYPE_CAPTION_PX;
pub const SECTION_HEADER_GAP_PX: f32 = 6.0;
pub const SECTION_HEADER_PADDING_LEFT_PX: f32 = 8.0;
pub const SECTION_HEADER_PADDING_RIGHT_PX: f32 = 4.0;
pub const COUNT_BADGE_TEXT_PX: f32 = TYPE_META_PX;
pub const COUNT_BADGE_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const COUNT_BADGE_PADDING_X_PX: f32 = 4.0;
pub const COUNT_BADGE_TONE_BG_PERCENT: u32 = 16;
pub const TREE_HEADER_HEIGHT_PX: f32 = 48.0;
pub const TREE_TITLE_TEXT_PX: f32 = 16.0;
pub const REVIEW_BODY_PADDING_X_PX: f32 = 14.0;
pub const REVIEW_BODY_PADDING_TOP_PX: f32 = 12.0;
pub const REVIEW_BODY_PADDING_BOTTOM_PX: f32 = 16.0;
pub const REVIEW_BODY_GAP_PX: f32 = 14.0;
pub const SPLIT_HIT_WIDTH_PX: f32 = SPLIT_HIT_PX;
pub const SPLIT_LINE_WIDTH_PX: f32 = SPLIT_LINE_PX;
pub const DIFF_DEFAULT_HEIGHT_PX: f32 = 360.0;
pub const DIFF_MIN_HEIGHT_PX: f32 = 140.0;
pub const DIFF_MAX_HEIGHT_PX: f32 = 640.0;
pub const REF_ROW_HEIGHT_PX: f32 = ROW_H_PX;
pub const SIDEBAR_GROUP_HEADING_HEIGHT_PX: f32 = REF_ROW_HEIGHT_PX;
const _: () = assert!(SECTION_HEADER_HEIGHT_PX == REF_ROW_HEIGHT_PX);
pub const REBASE_STEP_ROW_HEIGHT_PX: f32 = ROW_H_PX;
pub const REF_ROW_INDENT_PX: f32 = 14.0;
pub const REF_ROW_INSET_PX: f32 = 4.0;
pub const REF_ROW_PADDING_X_PX: f32 = 8.0;
pub const REF_ROW_GAP_PX: f32 = 6.0;
pub const REF_ROW_TEXT_PX: f32 = TYPE_ROW_SECONDARY_PX;
pub const REF_ROW_COUNTER_TEXT_PX: f32 = 11.0;
pub const REF_ROW_COUNTER_GAP_PX: f32 = 6.0;
pub const REF_ROW_HEAD_BAR_PX: f32 = 2.0;
pub const COMMIT_ROW_HEIGHT_PX: f32 = ROW_H_PX;
pub const COMMIT_OVERSCAN_ROWS: usize = 8;
pub const COMMIT_INITIAL_VIEWPORT_ROWS: usize = 40;
pub const COMMIT_PREFETCH_VIEWPORTS: usize = 3;
pub const REPO_PR_ROW_HEIGHT_PX: f32 = ROW_H_THREE_PX;
pub const REPO_PR_ROW_COMPACT_HEIGHT_PX: f32 = ROW_H_PX;
pub const PR_GROUP_CAPTION_HEIGHT_PX: f32 = CAPTION_H_PX;
pub const PR_NAV_NODE_HEIGHT_PX: f32 = ROW_H_PX;
pub const PR_NAV_NODE_PADDING_X_PX: f32 = 8.0;
pub const PR_FILTER_POPOVER_WIDTH_PX: f32 = 520.0;

pub const CENTRE_TAB_HEIGHT_PX: f32 = 24.0;
pub const CENTRE_TAB_PADDING_X_PX: f32 = 8.0;
pub const CENTRE_TAB_GAP_PX: f32 = 4.0;
pub const CENTRE_TABS_PADDING_PX: f32 = 2.0;
pub const CENTRE_TABS_RADIUS_PX: f32 = RADIUS_MD_PX;
pub const CENTRE_TAB_RADIUS_PX: f32 = RADIUS_MD_PX;
pub const CENTRE_TAB_TEXT_PX: f32 = 11.0;
pub const CENTRE_BAR_GAP_PX: f32 = 8.0;
pub const CENTRE_BAR_PADDING_PX: f32 = 8.0;
pub const UNDERLINE_TAB_PADDING_X_PX: f32 = 10.0;
pub const UNDERLINE_TAB_PADDING_Y_PX: f32 = 8.0;
pub const REVIEW_CARD_PADDING_X_PX: f32 = 12.0;
pub const REVIEW_CARD_PADDING_Y_PX: f32 = 10.0;
pub const REVIEW_DETAIL_ROW_PADDING_X_PX: f32 = 10.0;
pub const REVIEW_DETAIL_ROW_PADDING_Y_PX: f32 = 5.0;
pub const REVIEW_DETAIL_VALUE_GAP_PX: f32 = 6.0;
pub const REVIEW_CALLOUT_PADDING_X_PX: f32 = 11.0;
pub const REVIEW_CALLOUT_PADDING_Y_PX: f32 = 9.0;
pub const REVIEW_ORDER_CIRCLE_PX: f32 = 22.0;
pub const SECTION_CAPTION_GAP_PX: f32 = 6.0;
pub const HISTORY_MENU_WIDTH_PX: f32 = 210.0;

pub const ICON_BUTTON_PADDING_PX: f32 = 4.0;
pub const GRAPH_LANE_WIDTH_PX: f32 = 10.0;
pub const GRAPH_VISIBLE_LANES: usize = 12;
pub const GRAPH_RAIL_WIDTH_PX: f32 = GRAPH_LANE_WIDTH_PX * (GRAPH_VISIBLE_LANES as f32 + 1.0);
pub const GRAPH_NODE_RADIUS_PX: f32 = 4.0;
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
pub const GRAPH_COLUMN_COUNT: usize = 6;
pub const GRAPH_MESSAGE_DEFAULT_PX: f32 = 360.0;
pub const GRAPH_COLUMN_DEFAULT_PX: [f32; GRAPH_COLUMN_COUNT] =
    [180.0, GRAPH_RAIL_WIDTH_PX, GRAPH_MESSAGE_DEFAULT_PX, 112.0, 64.0, 74.0];
pub const GRAPH_COLUMN_MIN_PX: [f32; GRAPH_COLUMN_COUNT] =
    [140.0, GRAPH_RAIL_MIN_PX, 180.0, 80.0, 48.0, 56.0];
pub const GRAPH_COLUMN_MAX_PX: [f32; GRAPH_COLUMN_COUNT] =
    [600.0, GRAPH_RAIL_WIDTH_PX, 1600.0, 400.0, 200.0, 400.0];
pub const GRAPH_HEADER_HEIGHT_PX: f32 = TABLE_HEADER_H_PX;
pub const GRAPH_INSIGHTS_HEIGHT_PX: f32 = 44.0;
pub const GRAPH_INSIGHTS_BAR_GAP_PX: f32 = 1.0;
pub const GRAPH_INSIGHTS_TOGGLE_INSET_PX: f32 = 4.0;
pub const GRAPH_CELL_PADDING_X_PX: f32 = 8.0;
pub const GRAPH_HEADER_TEXT_PX: f32 = 11.0;
pub const GRAPH_AUTHOR_TEXT_PX: f32 = 11.0;
pub const GRAPH_WHEN_TEXT_PX: f32 = 11.0;
pub const GRAPH_SHA_TEXT_PX: f32 = 10.5;
pub const GRAPH_ROW_ACCENT_BAR_PX: f32 = 2.0;
pub const GRAPH_WIP_TEXT_PX: f32 = 10.0;
pub const GRAPH_WIP_GAP_PX: f32 = 8.0;
pub const GRAPH_WIP_NAME_TEXT_PX: f32 = 10.5;
pub const GRAPH_WIP_OPEN_GAP_PX: f32 = 4.0;
pub const GRAPH_MESSAGE_TEXT_PX: f32 = TYPE_ROW_PRIMARY_PX;
pub const CODE_SEARCH_MAX_PATTERN_BYTES: usize = 4096;
pub const COMPARE_MAX_REVISION_BYTES: usize = 256;
pub const CODE_SEARCH_PANEL_MAX_HEIGHT_PX: f32 = 220.0;
pub const OWNERSHIP_LIST_MAX_HEIGHT_PX: f32 = 160.0;
pub const OWNERSHIP_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(300);
pub const REF_CHIP_LIMIT: usize = 1;
pub const REF_CHIP_HEIGHT_PX: f32 = 19.0;
pub const REF_CHIP_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const REF_CHIP_PADDING_X_PX: f32 = 7.0;
pub const REF_CHIP_GAP_PX: f32 = 5.0;
pub const REF_CHIP_TEXT_PX: f32 = TYPE_BADGE_PX;
pub const REF_LABEL_MAX_CHARS: usize = 18;
pub const REF_LABEL_MIN_PREFIX_CHARS: usize = 3;
pub const WORKTREE_PATH_MAX_CHARS: usize = 48;
pub const GRAPH_MENU_ROW_HEIGHT_PX: f32 = 40.0;
pub const BRANCH_CARD_WIDTH_PX: f32 = 300.0;
pub const GRAPH_MENU_ROW_GAP_PX: f32 = 6.0;
pub const GRAPH_MENU_ROW_PADDING_X_PX: f32 = 8.0;
pub const GRAPH_MENU_ROW_TEXT_PX: f32 = 11.0;
pub const GRAPH_MENU_DETAIL_TEXT_PX: f32 = TYPE_META_PX;
pub const GRAPH_MENU_READ_ONLY_TEXT_PX: f32 = 10.0;
pub const GRAPH_MENU_MAX_HEIGHT_PX: f32 = 300.0;
pub const SHORT_SHA_LEN: usize = 7;
pub const CONTENT_HASH_LEN: usize = 12;
pub const GRAPH_MENU_WIDTH_PX: f32 = 360.0;
pub const DIFF_ROW_HEIGHT_PX: f32 = ROW_H_DENSE_PX;
pub const DIFF_AUTOSCROLL_EDGE_PX: f32 = 24.0;
pub const DIFF_AUTOSCROLL_PX_PER_SECOND: f32 = 480.0;
pub const DIFF_AUTOSCROLL_MAX_FRAME_SECONDS: f32 = 0.05;
pub const DIFF_AUTOSCROLL_FIRST_FRAME_SECONDS: f32 = 1.0 / 60.0;
pub const DIFF_FONT_PX: f32 = TYPE_MONO_PX;
pub const DIFF_GUTTER_WIDTH_PX: f32 = 56.0;
pub const DIFF_GUTTER_PADDING_PX: f32 = 6.0;
pub const DIFF_MARKER_WIDTH_PX: f32 = 20.0;
pub const DIFF_BAR_WIDTH_PX: f32 = 2.0;
pub const DIFF_TAB_WIDTH: usize = 4;
pub const DIFF_HEADER_PADDING_X_PX: f32 = 12.0;
pub const DIFF_TOOLBAR_GAP_PX: f32 = 8.0;
pub const DEPENDENCY_TOKEN_UNDERLINE_PX: f32 = 1.0;
pub const DIFF_STICKY_MIN_HUNKS: usize = 2;
pub const DIFF_CONTEXT_LINES_PER_REQUEST: u32 = 20;
pub const DIFF_CONTEXT_GAP_PX: f32 = 12.0;
pub const DIFF_IMAGE_BLOCK_ROWS: usize = 8;
pub const DIFF_IMAGE_PADDING_PX: f32 = 8.0;
pub const DIFF_COMPOSER_ROWS: usize = 8;
pub const INLINE_THREAD_MAX_ROWS: usize = 24;
pub const INLINE_THREAD_HEADER_ROWS: usize = 1;
pub const INLINE_THREAD_LABEL_ROWS: usize = 1;
pub const INLINE_THREAD_COMMENT_CHROME_ROWS: usize = 2;
pub const INLINE_THREAD_COLLAPSED_COMMENT_ROWS: usize = 1;
pub const INLINE_THREAD_MINIMIZE_PROMPT_EXTRA_ROWS: usize = 1;
pub const INLINE_THREAD_MINIMIZE_PROMPT_HEIGHT_PX: f32 =
    DIFF_ROW_HEIGHT_PX * (1 + INLINE_THREAD_MINIMIZE_PROMPT_EXTRA_ROWS) as f32;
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
pub const INSPECTOR_DEFAULT_WIDTH_PX: f32 = PANE_ASIDE_DEFAULT_PX;
pub const INSPECTOR_MIN_WIDTH_PX: f32 = PANE_ASIDE_MIN_PX;
pub const INSPECTOR_MAX_WIDTH_PX: f32 = PANE_ASIDE_MAX_PX;
pub const PR_DETAIL_DEFAULT_WIDTH_PX: f32 = PANE_DETAIL_DEFAULT_PX;
pub const PR_DETAIL_MIN_WIDTH_PX: f32 = PANE_DETAIL_MIN_PX;
pub const PR_DETAIL_MAX_WIDTH_PX: f32 = PANE_DETAIL_MAX_PX;
pub const PANE_RAIL_WIDTH_PX: f32 = 44.0;
pub const DETAIL_TREE_INDENT_PX: f32 = 12.0;
pub const REVIEW_HEADER_HEIGHT_PX: f32 = 76.0;
pub const REVIEW_HEADER_TITLE_HEIGHT_PX: f32 = 40.0;
pub const REVIEW_HEADER_META_HEIGHT_PX: f32 = 24.0;
pub const REVIEW_HEADER_PADDING_Y_PX: f32 =
    (REVIEW_HEADER_HEIGHT_PX - REVIEW_HEADER_TITLE_HEIGHT_PX - REVIEW_HEADER_META_HEIGHT_PX) / 2.0;
pub const REVIEW_ACTION_GROUP_GAP_PX: f32 = 8.0;
pub const REVIEW_ACTION_BUTTON_HEIGHT_PX: f32 = CONTROL_H_PX;
pub const REVIEW_ACTION_HAIRLINE_HEIGHT_PX: f32 = 18.0;
pub const REVIEW_TREE_DEFAULT_WIDTH_PX: f32 = 320.0;
pub const REVIEW_TREE_MIN_WIDTH_PX: f32 = 220.0;
pub const REVIEW_TREE_MAX_WIDTH_PX: f32 = 480.0;
pub const REVIEW_SIDE_DEFAULT_WIDTH_PX: f32 = 380.0;
pub const REVIEW_SIDE_MIN_WIDTH_PX: f32 = 300.0;
pub const REVIEW_SIDE_MAX_WIDTH_PX: f32 = 560.0;
pub const REVIEW_THREAD_MIN_HEIGHT_PX: f32 = 52.0;
pub const REVIEW_PROGRESS_LINE_HEIGHT_PX: f32 = 2.0;
pub const REVIEW_PROGRESS_LINE_FRACTION: f32 = 0.35;
pub const COMPOSER_SUMMARY_MIN_HEIGHT_PX: f32 = 28.0;
pub const COMPOSER_DESCRIPTION_MIN_HEIGHT_PX: f32 = 56.0;
pub const POLICY_REASON_MIN_HEIGHT_PX: f32 = 56.0;
pub const SOURCE_EDITOR_MIN_HEIGHT_PX: f32 = 120.0;
pub const REVIEW_BODY_MIN_HEIGHT_PX: f32 = 120.0;
pub const REVIEW_PENDING_EDIT_HEIGHT_PX: f32 = 80.0;
pub const DETAIL_PADDING_PX: f32 = 16.0;
pub const DETAIL_SUBJECT_TEXT_PX: f32 = TYPE_TITLE_PX;
pub const DETAIL_SUBJECT_LINE_HEIGHT: f32 = 1.35;
pub const DETAIL_IDENTITY_LINE_HEIGHT: f32 = 1.3;
pub const DETAIL_IDENTITY_NAME_TEXT_PX: f32 = 12.5;
pub const DETAIL_IDENTITY_META_TEXT_PX: f32 = 11.5;
pub const DETAIL_IDENTITY_GAP_PX: f32 = 9.0;
pub const DETAIL_SECTION_GAP_PX: f32 = 12.0;
pub const DETAIL_HASH_TEXT_PX: f32 = TYPE_MONO_META_PX;
pub const DETAIL_HASH_ROW_GAP_PX: f32 = 4.0;
pub const DETAIL_HASH_CELL_GAP_PX: f32 = 8.0;
pub const DETAIL_HASH_LABEL_WIDTH_PX: f32 = 44.0;
pub const DETAIL_NOTE_GAP_PX: f32 = 8.0;
pub const DETAIL_BODY_TEXT_PX: f32 = TYPE_ROW_SECONDARY_PX;
pub const DETAIL_BODY_LINE_HEIGHT: f32 = TYPE_BODY_LINE;
pub const AVATAR_DETAIL_PX: f32 = 26.0;
pub const AVATAR_GRAPH_PX: f32 = 20.0;
pub const GRAPH_AUTHOR_GAP_PX: f32 = 6.0;
pub const AVATAR_TEXT_PX: f32 = 10.0;
pub const AVATAR_GRADIENT_ANGLE_DEG: f32 = 135.0;
pub const CONFLICT_ROW_HEIGHT_PX: f32 = ROW_H_DENSE_PX;
pub const CONFLICT_PANE_MAX_LINES: usize = 500;
pub const CONFLICT_PANES_HEIGHT_PX: f32 = 260.0;
pub const CONFLICT_FILES_WIDTH_PX: f32 = PANE_NAV_DEFAULT_PX;
pub const CONFLICT_HUNKS_MAX_HEIGHT_PX: f32 = 120.0;
pub const ISSUE_ROW_HEIGHT_PX: f32 = ROW_H_PX;
pub const ISSUE_ID_WIDTH_PX: f32 = 84.0;
pub const ISSUE_STATE_WIDTH_PX: f32 = 96.0;
pub const ISSUE_PRIORITY_WIDTH_PX: f32 = 84.0;
pub const ISSUE_ASSIGNEE_WIDTH_PX: f32 = 56.0;
pub const ISSUE_SOURCE_WIDTH_PX: f32 = 96.0;
pub const ISSUE_UPDATED_WIDTH_PX: f32 = 72.0;
pub const ISSUE_ACTIONS_WIDTH_PX: f32 = 84.0;
pub const ISSUE_AVATAR_PX: f32 = 20.0;
pub const REPO_PR_REVIEWER_AVATARS_MAX: usize = 3;
pub const REPO_PR_ROW_LABELS_MAX: usize = 2;
pub const REVIEW_SUMMARY_LABELS_MAX: usize = 4;
pub const REVIEW_SUMMARY_GAP_PX: f32 = 8.0;
pub const REVIEW_SUMMARY_PADDING_PX: f32 = 12.0;
pub const REVIEW_DESCRIPTION_CLAMP_PX: f32 = 128.0;
pub const REVIEW_DESCRIPTION_FADE_PX: f32 = 44.0;
pub const REVIEW_FADE_ANGLE_DEG: f32 = 180.0;
pub const REVIEW_BRANCH_COPIED_DURATION: std::time::Duration =
    std::time::Duration::from_millis(1400);
pub const ISSUE_DETAIL_WIDTH_PX: f32 = PANE_ASIDE_DEFAULT_PX;
pub const REBASE_ACTION_WIDTH_PX: f32 = 80.0;
pub const REBASE_WHEN_WIDTH_PX: f32 = 120.0;
pub const REBASE_MESSAGE_MIN_HEIGHT_PX: f32 = 56.0;
pub const MULTIPLAN_NOTE_MIN_HEIGHT_PX: f32 = 56.0;
pub const MULTIPLAN_NAME_FIELD_WIDTH_PX: f32 = 280.0;
pub const MULTIPLAN_WINDOW_FIELD_WIDTH_PX: f32 = 120.0;
pub const MULTIPLAN_POPOVER_WIDTH_PX: f32 = 420.0;
pub const MULTIPLAN_STEP_COLUMN_WIDTH_PX: f32 = 264.0;
pub const MULTIPLAN_NODE_GAP_PX: f32 = 8.0;
pub const MULTIPLAN_TITLE_MIN_WIDTH_PX: f32 = 120.0;
pub const MULTIPLAN_GOAL_MIN_WIDTH_PX: f32 = 160.0;
pub const MULTIPLAN_LABEL_LINES: usize = 2;
pub const FLOW_NODE_LABEL_LINES: usize = 1;
pub const MULTIPLAN_RELATES_DASH_PX: (f32, f32) = (2.0, 4.0);
pub const MULTIPLAN_LEGEND_SWATCH_PX: f32 = 20.0;
pub const MULTIPLAN_LEGEND_DASHES: usize = 4;
pub const MULTIPLAN_COLUMN_GAP_PX: f32 = 48.0;
pub const MULTIPLAN_GRAPH_HEIGHT_PX: f32 = 560.0;
pub const MULTIPLAN_COLUMN_HEADER_PX: f32 = 24.0;
pub const MULTIPLAN_NEXT_WIDTH_PX: f32 = 380.0;
pub const MULTIPLAN_SEARCH_WIDTH_PX: f32 = 320.0;
pub const MULTIPLAN_QUEUE_ROW_HEIGHT_PX: f32 = 44.0;
pub const MULTIPLAN_STEP_CIRCLE_PX: f32 = 20.0;
pub const MULTIPLAN_THEN_ROWS: usize = 2;
pub const MULTIPLAN_SKELETON_ROWS: usize = 6;
pub const MULTIPLAN_SKELETON_WIDTH_FRACTION: f32 = 0.8;
pub const INTEGRATION_COMMITS_MAX_HEIGHT_PX: f32 = 150.0;
pub const STAT_BAR_CELLS: usize = 5;
pub const STAT_CELL_WIDTH_PX: f32 = 11.0;
pub const STAT_CELL_HEIGHT_PX: f32 = 8.0;
pub const STAT_CELL_GAP_PX: f32 = 2.0;
pub const STAT_CELL_RADIUS_PX: f32 = RADIUS_SM_PX;
pub const STAT_SUMMARY_PADDING_X_PX: f32 = 16.0;
pub const STAT_SUMMARY_PADDING_Y_PX: f32 = 12.0;
pub const STAT_SUMMARY_PLAIN_PADDING_Y_PX: f32 = 8.0;
pub const STAT_SUMMARY_GAP_PX: f32 = 9.0;
pub const STAT_SUMMARY_TEXT_PX: f32 = 12.0;
pub const FILES_EYEBROW_TEXT_PX: f32 = TYPE_CAPTION_PX;
pub const FILES_EYEBROW_PADDING_TOP_PX: f32 = 12.0;
pub const FILES_TOOLBAR_GAP_PX: f32 = 8.0;
pub const FILES_TOOLBAR_PADDING_Y_PX: f32 = 4.0;
pub const FILE_ROW_TEXT_PX: f32 = TYPE_ROW_SECONDARY_PX;
pub const FILE_STATUS_COLUMN_PX: f32 = 20.0;
pub const WORKING_ROW_ACTION_PX: f32 = 28.0;
pub const WORKING_ROW_INSET_PX: f32 = 8.0;
pub const REVEAL_SPRING_STIFFNESS: f32 = 900.0;
pub const REVEAL_SPRING_DAMPING: f32 = 70.0;
pub const REVEAL_SPRING_MASS: f32 = 1.0;
pub const WORKING_BULK_PADDING_X_PX: f32 = 8.0;
pub const WORKING_BULK_PADDING_Y_PX: f32 = 2.0;
pub const WORKING_HEADER_GAP_PX: f32 = 4.0;
pub const FILE_ROW_GAP_PX: f32 = 6.0;
pub const FILE_META_TEXT_PX: f32 = 11.0;
pub const STATUS_CODE_WIDTH_PX: f32 = 15.0;
pub const STATUS_CODE_TEXT_PX: f32 = 11.0;
pub const INSPECTION_SHA_WIDTH_PX: f32 = 72.0;
pub const INSPECTION_AUTHOR_WIDTH_PX: f32 = 120.0;
pub const INSPECTION_DATE_WIDTH_PX: f32 = 120.0;
pub const INSPECTION_SUMMARY_WIDTH_PX: f32 = 220.0;
pub const BLAME_GUTTER_WIDTH_PX: f32 = 236.0;
pub const BLAME_HEAT_WIDTH_PX: f32 = 3.0;
pub const BLAME_GAP_PX: f32 = 6.0;
pub const BLAME_PADDING_RIGHT_PX: f32 = 6.0;
pub const BLAME_TEXT_PX: f32 = 11.0;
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
pub const SETTINGS_TREE_WIDTH_PX: f32 = PANE_NAV_DEFAULT_PX;
pub const SETTINGS_CONTROL_WIDTH_PX: f32 = 320.0;
pub const SETTINGS_ROW_DETAIL_GROW: f32 = 1.0;
pub const SETTINGS_ROW_DETAIL_BASIS_PX: f32 = 220.0;
pub const SETTINGS_VALUE_LABEL_WIDTH_PX: f32 = 180.0;
pub const SETTINGS_PAGE_MAX_WIDTH_PX: f32 = PAGE_MAX_FORM_PX;
pub const SETTINGS_GROUP_PADDING_X_PX: f32 = 16.0;
pub const SETTINGS_GROUP_GAP_PX: f32 = 16.0;
pub const SETTINGS_NUMBER_FIELD_MIN_WIDTH_PX: f32 = 120.0;
pub const SETTINGS_SLIDER_WIDTH_PX: f32 = 160.0;
pub const SETTINGS_NUMBER_CHAR_PX: f32 = 8.5;
pub const SETTINGS_NUMBER_FIELD_PADDING_PX: f32 = 32.0;
pub const SETTINGS_TEXT_MIN_HEIGHT_PX: f32 = CONTROL_H_PX;
pub const FLOW_IMPORT_TEXT_MIN_HEIGHT_PX: f32 = 160.0;
pub const STACK_RAIL_WIDTH_PX: f32 = PANE_NAV_DEFAULT_PX;
pub const STACK_GRAPH_INDENT_PX: f32 = 16.0;
pub const STACK_TREE_NAME_MAX_PX: f32 = 320.0;
pub const STACK_NUMBER_COLUMN_PX: f32 = 28.0;
pub const STACK_PULL_REQUEST_COLUMN_PX: f32 = 150.0;
pub const STACK_CI_COLUMN_PX: f32 = 100.0;
pub const STACK_SYNC_COLUMN_PX: f32 = 150.0;
pub const STACK_SKELETON_ROWS: usize = 9;
pub const STACK_RAIL_SKELETON_ROWS: usize = 4;
pub const STACK_CENTRE_GAP_PX: f32 = 12.0;
pub const STACK_TITLE_MAX_LINES: usize = 2;
pub const STACK_RAIL_BUTTON_GAP_PX: f32 = 6.0;
pub const STACK_EMPTY_HERO_TEXT_MAX_PX: f32 = 520.0;
pub const STACK_PLAN_MAX_WIDTH_PX: f32 = 720.0;
pub const STACK_PLAN_PICKER_MAX_HEIGHT_PX: f32 = 180.0;
pub const PURGE_FIELD_MIN_HEIGHT_PX: f32 = 72.0;
pub const CONTEXT_MENU_WIDTH_PX: f32 = 360.0;
pub const CONTEXT_MENU_VIEWPORT_MARGIN_PX: f32 = 12.0;
pub const INSIGHTS_CELL_GAP_PX: f32 = 2.0;
pub const INSIGHTS_HEAT_ROW_PX: f32 = 14.0;
pub const INSIGHTS_BAR_INSET_PX: f32 = 0.5;
pub const INSIGHTS_BAR_MAX_WIDTH_PX: f32 = 32.0;
pub const INSIGHTS_HEAT_OPACITY: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
pub const INSIGHTS_FIELD_WIDTH_PX: f32 = 180.0;
pub const INSIGHTS_GRID_GAP_PX: f32 = 12.0;
pub const INSIGHTS_PANEL_PADDING_PX: f32 = PANEL_PAD_PX;
pub const INSIGHTS_PANEL_TITLE_HEIGHT_PX: f32 = PANEL_HEADER_H_PX;
pub const INSIGHTS_BAR_HEIGHT_PX: f32 = 200.0;
pub const INSIGHTS_AXIS_LABEL_HALF_PX: f32 = 7.0;
pub const INSIGHTS_AXIS_CHAR_PX: f32 = 7.0;
pub const INSIGHTS_AXIS_GUTTER_PAD_PX: f32 = 8.0;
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
pub const INSIGHTS_STAT_VALUE_PX: f32 = TYPE_STAT_PX;
pub const INSIGHTS_SKELETON_HEIGHT_PX: f32 = 96.0;
pub const INSIGHTS_STATE_HEIGHT_PX: f32 = 96.0;
pub const SKELETON_LINE_HEIGHT_PX: f32 = 12.0;
pub const ISSUE_CARD_SKELETON_LONG: f32 = 0.9;
pub const ISSUE_CARD_SKELETON_SHORT: f32 = 0.6;
pub const PR_SKELETON_ROWS: usize = 8;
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
pub const INSIGHTS_DASHBOARD_BAR_PADDING_Y_PX: f32 = 8.0;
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
pub const CI_BAR_HEIGHT_PX: f32 = 6.0;

pub const TOOLTIP_MIN_WIDTH_PX: f32 = 96.0;
pub const TOOLTIP_MAX_WIDTH_PX: f32 = 360.0;
pub const TOOLTIP_PADDING_X_PX: f32 = SPACE_2_PX;
pub const TOOLTIP_PADDING_Y_PX: f32 = SPACE_1_PX;
pub const TOOLTIP_CONTENT_WIDTH_PX: f32 =
    TOOLTIP_MAX_WIDTH_PX - 2.0 * (TOOLTIP_PADDING_X_PX + PANEL_BORDER_PX);
pub const TOOLTIP_ROW_GAP_PX: f32 = 8.0;
pub const TOOLTIP_LABEL_WIDTH_PX: f32 = 56.0;
pub const TOOLTIP_TEXT_PX: f32 = 11.0;
pub const COMMIT_CARD_WIDTH_PX: f32 = 380.0;
pub const COMMIT_CARD_GAP_PX: f32 = 8.0;
pub const COMMIT_CARD_OPEN_DELAY_MS: u64 = HOVERCARD_OPEN_MS;
pub const COMMIT_CARD_CLOSE_DELAY_MS: u64 = HOVERCARD_CLOSE_MS;
pub const COMMIT_CARD_BODY_MAX_HEIGHT_PX: f32 = 144.0;
pub const COMMIT_CARD_HEADER_PADDING_X_PX: f32 = 14.0;
pub const COMMIT_CARD_HEADER_PADDING_Y_PX: f32 = 10.0;
pub const COMMIT_CARD_BODY_PADDING_PX: f32 = 14.0;
pub const COMMIT_CARD_SECTION_GAP_PX: f32 = 12.0;
pub const COMMIT_CARD_FIELD_GAP_PX: f32 = 4.0;
pub const COMMIT_CARD_IDENTITY_GAP_PX: f32 = 8.0;
pub const COMMIT_CARD_IDENTITY_ROW_GAP_PX: f32 = 6.0;
pub const COMMIT_CARD_CHIP_GAP_PX: f32 = 5.0;
pub const COMMIT_CARD_FIELDS_GAP_PX: f32 = 8.0;
pub const COMMIT_CARD_ISSUE_MARGIN_TOP_PX: f32 = 6.0;
pub const COMMIT_CARD_PARENT_LINE_GAP_PX: f32 = 2.0;
pub const COMMIT_CARD_SUMMARY_TEXT_PX: f32 = TYPE_TITLE_PX;
pub const COMMIT_CARD_TEXT_PX: f32 = 11.0;
pub const COMMIT_CARD_LABEL_TEXT_PX: f32 = 10.0;
pub const COMMIT_CARD_AVATAR_PX: f32 = 24.0;
pub const FLOW_RUN_BRIEF_MIN_HEIGHT_PX: f32 = 72.0;
pub const FLOW_RUN_PLAN_MIN_HEIGHT_PX: f32 = 120.0;
pub const FLOW_HEADER_GAP_PX: f32 = 8.0;
pub const FLOW_MORE_MENU_WIDTH_PX: f32 = 160.0;
pub const FLOW_RAIL_SEARCH_PADDING_PX: f32 = 8.0;
pub const FLOW_RUN_COLUMN_STATUS_PX: f32 = 150.0;
pub const FLOW_RUN_COLUMN_ID_PX: f32 = 84.0;
pub const FLOW_RUN_COLUMN_TIME_PX: f32 = 84.0;
pub const FLOW_RUN_COLUMN_FLEX_MIN_PX: f32 = 96.0;
pub const FLOW_RUN_ROW_HEIGHT_PX: f32 = ROW_H_PX;
pub const FLOW_RUN_ROW_PADDING_X_PX: f32 = 12.0;
pub const FLOW_RUN_ROW_GAP_PX: f32 = 8.0;
pub const MODAL_SCRIM: Tint = tint(0x000000, 55);

pub const CANVAS_EDGE_WIDTH_PX: f32 = 1.5;
pub const CANVAS_EDGE_OPACITY: f32 = 0.6;
pub const CANVAS_WHEEL_LINE_PX: f32 = 16.0;
pub const CANVAS_WHEEL_ZOOM_PER_PX: f32 = 0.01;
pub const CANVAS_CARD_PADDING_PX: f32 = 8.0;
pub const CANVAS_CARD_GAP_PX: f32 = 4.0;
pub const CANVAS_CARD_RADIUS_PX: f32 = RADIUS_MD_PX;
pub const CANVAS_TITLE_MAX_LINES: usize = 2;
pub const CANVAS_TITLE_TEXT_PX: f32 = TYPE_ROW_PRIMARY_PX;
pub const CANVAS_TITLE_LINE_PX: f32 = 18.0;
pub const CANVAS_META_TEXT_PX: f32 = TYPE_META_PX;
pub const CANVAS_META_LINE_PX: f32 = 16.0;
pub const CANVAS_CARD_BORDER_PX: f32 = 1.0;
pub const CANVAS_RESIZE_HANDLE_PX: f32 = 8.0;
pub const CANVAS_SKELETON_MARGIN_PX: f32 = 32.0;
pub const CANVAS_SKELETON_CARD_WIDTH_PX: f32 = 240.0;
pub const CANVAS_SKELETON_CARD_HEIGHT_PX: f32 = 72.0;
pub const CANVAS_SKELETON_CARDS: [(f32, f32); 4] =
    [(0.0, 0.0), (56.0, 96.0), (56.0, 192.0), (112.0, 288.0)];
pub const CANVAS_SKELETON_TRUNKS: [(f32, f32, f32); 2] =
    [(28.0, 72.0, 156.0), (84.0, 168.0, 156.0)];
pub const CANVAS_PROGRESS_HEIGHT_PX: f32 = 3.0;
pub const CANVAS_LABEL_TEXT_PX: f32 = 10.0;
pub const CANVAS_LABEL_PADDING_X_PX: f32 = 4.0;
pub const CANVAS_FRAME_TITLE_TEXT_PX: f32 = 12.0;
pub const CANVAS_CONTROL_MARGIN_PX: f32 = 16.0;
pub const CANVAS_ZOOM_LABEL_WIDTH_PX: f32 = 40.0;
pub const CANVAS_MINIMAP_NODE_OPACITY: f32 = 0.7;
pub const CANVAS_LABEL_CHAR_PX: f32 = 5.6;
pub const CANVAS_LABEL_HEIGHT_PX: f32 = 14.0;
pub const CANVAS_LABEL_GAP_PX: f32 = 4.0;
pub const CANVAS_ARROW_LENGTH_PX: f32 = 9.0;
pub const CANVAS_ARROW_HALF_WIDTH_PX: f32 = 4.5;
pub const FLOW_NODE_WIDTH_PX: f32 = workspace_runtime::flows::FLOW_NODE_WIDTH as f32;
pub const FLOW_NODE_KIND_ROW_PX: f32 = 18.0;
pub const FLOW_NODE_LABEL_ROW_PX: f32 = 20.0;
pub const FLOW_NODE_META_ROW_PX: f32 = 16.0;
pub const FLOW_NODE_KIND_TEXT_PX: f32 = 11.0;
pub const FLOW_NODE_ACCENT_BAR_PX: f32 = 4.0;
pub const FLOW_NODE_LABEL_TEXT_PX: f32 = 14.0;
pub const FLOW_NODE_META_TEXT_PX: f32 = 10.0;
pub const FLOW_PORT_HEIGHT_PX: f32 = 16.0;
pub const FLOW_PORT_OVERLAP_PX: f32 = 6.0;
pub const FLOW_PORT_HANDLE_PX: f32 = 8.0;
pub const FLOW_PORT_HIT_PX: f32 = 16.0;
pub const FLOW_PORT_PADDING_X_PX: f32 = 6.0;
pub const FLOW_PORT_TEXT_PX: f32 = 10.0;
pub const FLOW_PALETTE_GAP_PX: f32 = 6.0;

pub const AGENT_RUN_ROW_HEIGHT_PX: f32 = 44.0;
pub const AGENT_RUN_ROW_PADDING_X_PX: f32 = 8.0;
pub const AGENT_RUN_ROW_GAP_PX: f32 = 8.0;
pub const AGENT_RUN_ICON_BOX_PX: f32 = 28.0;
pub const AGENT_TONE_WASH_ALPHA: u32 = 0x26;
pub const AGENT_CONSOLE_HEIGHT_PX: f32 = 300.0;
pub const AGENT_RUN_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
pub const AGENT_TIMELINE_RAIL_PX: f32 = 1.0;
pub const AGENT_TIMELINE_GAP_PX: f32 = 8.0;
pub const AGENT_INSPECTOR_GAP_PX: f32 = 16.0;
pub const DEPENDENCY_COLUMN_ECOSYSTEM_PX: f32 = 84.0;
pub const DEPENDENCY_COLUMN_MANIFEST_PX: f32 = 150.0;
pub const DEPENDENCY_COLUMN_VERSION_PX: f32 = 88.0;
pub const DEPENDENCY_COLUMN_UPDATE_PX: f32 = 72.0;
pub const DEPENDENCY_COLUMN_VERSIONS_PX: f32 = 168.0;
pub const DEPENDENCY_COLUMN_ADVISORIES_PX: f32 = 108.0;
pub const DEPENDENCY_COLUMN_AGE_PX: f32 = 64.0;
pub const DEPENDENCY_COLUMN_STATUS_PX: f32 = 240.0;
pub const DEPENDENCY_DETAIL_KEY_PX: f32 = 56.0;
pub const DEPENDENCY_PILL_BACKGROUND_PERCENT: u32 = 14;
pub const DEPENDENCY_PILL_BORDER_PERCENT: u32 = 38;
pub const QUIET_PILL_BACKGROUND_PERCENT: u32 = 0;
pub const DEPENDENCY_CHIP_BACKGROUND_PERCENT: u32 = 10;
pub const DEPENDENCY_CHIP_BORDER_PERCENT: u32 = 40;
pub const DEPENDENCY_CHIP_TEXT_PX: f32 = 10.5;
pub const DEPENDENCY_DOT_HOLLOW_BORDER_PX: f32 = 1.5;
pub const DEPENDENCY_DOT_PX: f32 = 6.0;
pub const DEPENDENCY_PILL_HEIGHT_PX: f32 = 18.0;
pub const DEPENDENCY_CHIP_PADDING_X_PX: f32 = 6.0;
pub const DEPENDENCY_MAJOR_FILL_PERCENT: u32 = 10;
pub const DEPENDENCY_VERSION_TEXT_PX: f32 = 11.5;
pub const DEPENDENCY_TABLE_TEXT_PX: f32 = 12.0;
pub const DEPENDENCY_TITLE_TEXT_PX: f32 = 16.0;
pub const DEPENDENCY_PILLS_MARGIN_PX: f32 = 10.0;
pub const DEPENDENCY_SECTION_MARGIN_PX: f32 = 16.0;
pub const DEPENDENCY_SECTION_PADDING_PX: f32 = 12.0;
pub const DEPENDENCY_TOOLBAR_PADDING_Y_PX: f32 = 8.0;
pub const DEPENDENCY_CHIPS_PADDING_Y_PX: f32 = 7.0;
pub const DEPENDENCY_BAR_PADDING_X_PX: f32 = 12.0;
pub const DEPENDENCY_DETAIL_PADDING_TOP_PX: f32 = 14.0;
pub const DEPENDENCY_DETAIL_PADDING_X_PX: f32 = 16.0;
pub const DEPENDENCY_DETAIL_PADDING_BOTTOM_PX: f32 = 20.0;
pub const DEPENDENCY_FACET_CHIP_HEIGHT_PX: f32 = 24.0;
pub const DEPENDENCY_FACET_CHIP_PADDING_X_PX: f32 = 10.0;
pub const DEPENDENCY_FACET_SELECTED_BACKGROUND_PERCENT: u32 = 16;
pub const DEPENDENCY_FACET_SELECTED_BORDER_PERCENT: u32 = 40;
pub const AGENT_MAP_FRAME_GAP_PX: f32 = 24.0;
pub const AGENT_METRICS_KIND_COLUMN_PX: f32 = 120.0;
pub const AGENT_METRICS_NUMBER_COLUMN_PX: f32 = 84.0;
pub const AGENT_METRICS_DAY_COLUMN_PX: f32 = 96.0;
pub const AGENT_METRICS_THROUGHPUT_DAYS: usize = 14;
