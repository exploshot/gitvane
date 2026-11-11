use std::cell::Cell;

use gpui::{App, WindowAppearance};
use shared_types::durable::{
    AppearanceAccent, AppearanceSettings, AppearanceTheme, DEFAULT_UI_FONT_SIZE_PX, SurfaceDensity,
};

const VIOLET: u32 = 0xad9cff;
const BASE_REM_PX: f32 = 16.0;
const PERCENT: f32 = 100.0;
const ROW_PADDING_COMPACT_PX: f32 = 8.0;
const ROW_PADDING_COMFORTABLE_PX: f32 = 12.0;
const ROW_PADDING_SPACIOUS_PX: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub background: u32,
    pub surface: u32,
    pub surface_raised: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub text_secondary: u32,
    pub panel_background: u32,
    pub panel_border: u32,
    pub status_bar_border: u32,
    pub diff_addition_bg: u32,
    pub diff_deletion_bg: u32,
    pub diff_hunk_bg: u32,
    pub diff_selected_bg: u32,
    pub accent: u32,
    pub row_padding_y_px: f32,
    pub font_size_px: f32,
    pub rem_size_px: f32,
}

const DARK: Palette = Palette {
    background: 0x0f1115,
    surface: 0x171a21,
    surface_raised: 0x1e222b,
    border: 0x2a2f3a,
    text: 0xe6e8ee,
    text_muted: 0x8b93a5,
    text_secondary: 0x98a1b1,
    panel_background: 0x12141b,
    panel_border: 0x1a1e27,
    status_bar_border: 0x232733,
    diff_addition_bg: 0x14291d,
    diff_deletion_bg: 0x2f171b,
    diff_hunk_bg: 0x1b2030,
    diff_selected_bg: 0x2b3a63,
    accent: VIOLET,
    row_padding_y_px: ROW_PADDING_COMFORTABLE_PX,
    font_size_px: DEFAULT_UI_FONT_SIZE_PX as f32,
    rem_size_px: BASE_REM_PX,
};

const LIGHT: Palette = Palette {
    background: 0xf6f7f9,
    surface: 0xffffff,
    surface_raised: 0xeceef2,
    border: 0xd5d9e0,
    text: 0x1c2028,
    text_muted: 0x5f6878,
    text_secondary: 0x4a5262,
    panel_background: 0xffffff,
    panel_border: 0xe1e4ea,
    status_bar_border: 0xdfe2e8,
    diff_addition_bg: 0xd7f0df,
    diff_deletion_bg: 0xf8dadd,
    diff_hunk_bg: 0xe3e8f4,
    diff_selected_bg: 0xc6d4f5,
    ..DARK
};

fn accent_color(accent: AppearanceAccent) -> u32 {
    match accent {
        AppearanceAccent::Violet => VIOLET,
        AppearanceAccent::Blue => BLUE,
        AppearanceAccent::Teal => TEAL,
        AppearanceAccent::Rose => 0xfb7185,
        AppearanceAccent::Amber => 0xfbbf24,
    }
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

pub fn accent_swatch(option: &str) -> Option<u32> {
    ACCENTS.into_iter().find(|accent| accent_name(*accent) == option).map(accent_color)
}

fn row_padding(density: SurfaceDensity) -> f32 {
    match density {
        SurfaceDensity::Compact => ROW_PADDING_COMPACT_PX,
        SurfaceDensity::Comfortable => ROW_PADDING_COMFORTABLE_PX,
        SurfaceDensity::Spacious => ROW_PADDING_SPACIOUS_PX,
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
        accent: accent_color(appearance.accent),
        row_padding_y_px: row_padding(appearance.density),
        font_size_px: f32::from(appearance.font_size_px),
        rem_size_px: BASE_REM_PX * f32::from(appearance.scale_percent) / PERCENT,
        ..base
    }
}

thread_local! {
    static CURRENT: Cell<Palette> = const { Cell::new(DARK) };
}

pub fn palette() -> Palette {
    CURRENT.with(Cell::get)
}

pub fn apply(appearance: &AppearanceSettings, cx: &mut App) {
    let system_dark =
        matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
    CURRENT.with(|current| current.set(resolve(appearance, system_dark)));
    cx.refresh_windows();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceDraft {
    FontSize(u8),
    ScalePercent(u16),
}

pub fn preview(draft: AppearanceDraft, cx: &mut App) {
    CURRENT.with(|current| {
        let shown = current.get();
        current.set(match draft {
            AppearanceDraft::FontSize(px) => Palette { font_size_px: f32::from(px), ..shown },
            AppearanceDraft::ScalePercent(percent) => {
                Palette { rem_size_px: BASE_REM_PX * f32::from(percent) / PERCENT, ..shown }
            }
        })
    });
    cx.refresh_windows();
}

pub const WARNING: u32 = 0xe0a64a;
pub const DANGER: u32 = 0xe5646e;
pub const SUCCESS: u32 = 0x4fb477;

pub const RAIL_WIDTH_PX: f32 = 56.0;
pub const TITLEBAR_HEIGHT_PX: f32 = 52.0;
pub const TITLEBAR_INSET_PX: f32 = if cfg!(target_os = "macos") { 72.0 } else { 12.0 };
pub const TRAFFIC_LIGHT_X_PX: f32 = 10.0;
pub const TRAFFIC_LIGHT_Y_PX: f32 = 24.0;
pub const DASHBOARD_PADDING_PX: f32 = 16.0;
pub const DASHBOARD_GAP_PX: f32 = 16.0;
pub const GRID_GAP_PX: f32 = 20.0;
pub const PANEL_PADDING_X_PX: f32 = 16.0;
pub const MENU_WIDTH_PX: f32 = 200.0;
pub const SETTINGS_ASIDE_WIDTH_PX: f32 = 280.0;
pub const TOAST_WIDTH_PX: f32 = 360.0;
pub const TOAST_RIGHT_OFFSET_PX: f32 = 16.0;
pub const TOAST_STATUS_BAR_GAP_PX: f32 = 12.0;
pub const TOAST_BOTTOM_OFFSET_PX: f32 = STATUS_BAR_HEIGHT_PX + TOAST_STATUS_BAR_GAP_PX;
pub const TOAST_SUCCESS_DURATION: std::time::Duration = std::time::Duration::from_millis(5000);
pub const TOAST_ERROR_DURATION: std::time::Duration = std::time::Duration::from_millis(10_000);
pub const TOAST_QUEUE_LIMIT: usize = 20;
pub const TOAST_VISIBLE_LIMIT: usize = 3;
pub const MESSAGE_GROUP_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);
pub const MESSAGE_LIMIT: usize = 100;
pub const MESSAGE_LIST_MAX_HEIGHT_PX: f32 = 240.0;
pub const DISABLED_OPACITY: f32 = 0.4;
pub const COLUMN_MIN_WIDTH_PX: f32 = 392.0;
pub const STATUS_DOT_PX: f32 = 8.0;
pub const ICON_CHIP_PX: f32 = 10.0;
pub const ICON_TINY_PX: f32 = 11.0;
pub const ICON_BRANCH_PX: f32 = 12.0;
pub const ICON_STATUS_PX: f32 = 13.0;
pub const ICON_NAV_PX: f32 = 14.0;
pub const ICON_CONTROL_PX: f32 = 15.0;
pub const ICON_DEFAULT_PX: f32 = 16.0;
pub const ICON_ROW_PX: f32 = 17.0;
pub const ICON_CARD_PX: f32 = 18.0;
pub const ICON_UTILITY_PX: f32 = 19.0;
pub const ICON_RAIL_PX: f32 = 20.0;
pub const ICON_SIZE_PX: f32 = ICON_NAV_PX;
pub const PANEL_BORDER_PX: f32 = 1.0;
pub const CELL_GAP_PX: f32 = 12.0;
pub const BRANCH_WIDTH_PX: f32 = 120.0;
pub const STATUS_CELL_WIDTH_PX: f32 = 208.0;
pub const ACTION_WIDTH_PX: f32 = 260.0;
pub const NAME_MIN_WIDTH_PX: f32 = 160.0;
pub const ROW_LEADING_WIDTH_PX: f32 = ICON_SIZE_PX + CELL_GAP_PX + STATUS_DOT_PX;
pub const DATA_SPAN_WIDTH_PX: f32 = BRANCH_WIDTH_PX + 2.0 * (STATUS_CELL_WIDTH_PX + CELL_GAP_PX);
pub const RECENTS_TABLE_WIDTH_PX: f32 = 2.0 * (PANEL_BORDER_PX + PANEL_PADDING_X_PX)
    + ROW_LEADING_WIDTH_PX
    + NAME_MIN_WIDTH_PX
    + DATA_SPAN_WIDTH_PX
    + ACTION_WIDTH_PX
    + 3.0 * CELL_GAP_PX;
pub const STATUS_BAR_HEIGHT_PX: f32 = 28.0;
pub const STATUS_BAR_GAP_PX: f32 = 14.0;
pub const STATUS_BAR_PADDING_X_PX: f32 = 14.0;
pub const STATUS_BAR_TEXT_PX: f32 = 11.5;
pub const STATUS_BAR_SYNC_GAP_PX: f32 = 6.0;
pub const STATUS_BAR_SYNC_TEXT_PX: f32 = 11.0;
pub const PREVIEW_CARD_GAP_PX: f32 = 8.0;
pub const TEAL: u32 = 0x2dd4bf;
pub const BLUE: u32 = 0x4c8dff;
pub const MESSAGE_POPOVER_WIDTH_PX: f32 = 512.0;
pub const MESSAGE_POPOVER_GAP_PX: f32 = 4.0;
pub const MONO_FONT_FAMILY: &str =
    if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };
pub const JOB_HISTORY_LIMIT: usize = 5;
pub const PROGRESS_TRACK_WIDTH_PX: f32 = 48.0;
pub const PROGRESS_TRACK_HEIGHT_PX: f32 = 4.0;
pub const JOBS_PANEL_WIDTH_PX: f32 = 392.0;
pub const SHORTCUTS_MODAL_WIDTH_PX: f32 = 420.0;
pub const PALETTE_WIDTH_PX: f32 = 520.0;
pub const SETTINGS_WATCH_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);
pub const MODEL_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
pub const MODEL_LOGIN_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
pub const MODEL_MIN_CONCURRENCY: usize =
    shared_types::account_registry::DEFAULT_ACCOUNT_CONCURRENCY_CAP;
pub const MODEL_ENDPOINT_PREFIX: &str = "https://";
pub const PROFILE_WRITER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
pub const SIDEBAR_DEFAULT_WIDTH_PX: f32 = 280.0;
pub const SIDEBAR_MIN_WIDTH_PX: f32 = 200.0;
pub const SIDEBAR_MAX_WIDTH_PX: f32 = 520.0;
pub const SPLIT_HANDLE_WIDTH_PX: f32 = 4.0;
pub const DIFF_DEFAULT_HEIGHT_PX: f32 = 360.0;
pub const DIFF_MIN_HEIGHT_PX: f32 = 140.0;
pub const DIFF_MAX_HEIGHT_PX: f32 = 640.0;
pub const REF_ROW_HEIGHT_PX: f32 = 26.0;
pub const REF_ROW_INDENT_PX: f32 = 12.0;
pub const REF_ROW_GAP_PX: f32 = 8.0;
pub const OPERATION_BANNER_PADDING_Y_PX: f32 = 6.0;
pub const COMMIT_ROW_HEIGHT_PX: f32 = 28.0;
pub const COMMIT_OVERSCAN_ROWS: usize = 8;
pub const COMMIT_INITIAL_VIEWPORT_ROWS: usize = 40;
pub const COMMIT_PREFETCH_ROWS: usize = 200;
pub const GRAPH_LANE_WIDTH_PX: f32 = 10.0;
pub const GRAPH_VISIBLE_LANES: usize = 12;
pub const GRAPH_RAIL_WIDTH_PX: f32 = GRAPH_LANE_WIDTH_PX * (GRAPH_VISIBLE_LANES as f32 + 1.0);
pub const GRAPH_NODE_RADIUS_PX: f32 = 4.0;
pub const GRAPH_EDGE_WIDTH_PX: f32 = 1.5;
pub const GRAPH_LANE_COLORS: [u32; 12] = [
    0x60a5fa, 0xf472b6, 0x34d399, 0xfbbf24, 0xa78bfa, 0xf87171, 0x22d3ee, 0xfb923c, 0x818cf8,
    0xa3e635, 0xe879f9, 0x2dd4bf,
];
pub const COMMIT_AUTHOR_WIDTH_PX: f32 = 140.0;
pub const COMMIT_SHA_WIDTH_PX: f32 = 64.0;
pub const COMMIT_DATE_WIDTH_PX: f32 = 120.0;
pub const GRAPH_AUTHOR_MIN_PX: f32 = 80.0;
pub const GRAPH_AUTHOR_MAX_PX: f32 = 400.0;
pub const GRAPH_SHA_MIN_PX: f32 = 56.0;
pub const GRAPH_SHA_MAX_PX: f32 = 400.0;
pub const GRAPH_DATE_MIN_PX: f32 = 48.0;
pub const GRAPH_DATE_MAX_PX: f32 = 200.0;
pub const GRAPH_HEADER_HEIGHT_PX: f32 = 22.0;
pub const CODE_SEARCH_MAX_PATTERN_BYTES: usize = 4096;
pub const CODE_SEARCH_PANEL_MAX_HEIGHT_PX: f32 = 220.0;
pub const REF_CHIP_LIMIT: usize = 3;
pub const GRAPH_MENU_MAX_HEIGHT_PX: f32 = 240.0;
pub const SHORT_SHA_LEN: usize = 7;
pub const GRAPH_MENU_WIDTH_PX: f32 = 240.0;
pub const DIFF_GUTTER_WIDTH_PX: f32 = 48.0;
pub const DIFF_IMAGE_BLOCK_ROWS: usize = 8;
pub const DIFF_IMAGE_PADDING_PX: f32 = 8.0;
pub const INSPECTOR_DEFAULT_WIDTH_PX: f32 = 320.0;
pub const INSPECTOR_MIN_WIDTH_PX: f32 = 230.0;
pub const INSPECTOR_MAX_WIDTH_PX: f32 = 520.0;
pub const PANE_RAIL_WIDTH_PX: f32 = 44.0;
pub const DETAIL_TREE_INDENT_PX: f32 = 12.0;
pub const WORKING_COLUMN_HEIGHT_PX: f32 = 400.0;
pub const COMPOSER_SUMMARY_MIN_HEIGHT_PX: f32 = 28.0;
pub const COMPOSER_DESCRIPTION_MIN_HEIGHT_PX: f32 = 56.0;
pub const SOURCE_EDITOR_MIN_HEIGHT_PX: f32 = 120.0;
pub const DETAIL_BODY_MAX_HEIGHT_PX: f32 = 96.0;
pub const CONFLICT_ROW_HEIGHT_PX: f32 = 22.0;
pub const CONFLICT_PANE_MAX_LINES: usize = 500;
pub const CONFLICT_PANES_HEIGHT_PX: f32 = 260.0;
pub const CONFLICT_FILES_WIDTH_PX: f32 = 200.0;
pub const REBASE_ACTION_WIDTH_PX: f32 = 64.0;
pub const REBASE_MESSAGE_MIN_HEIGHT_PX: f32 = 56.0;
pub const STAT_BAR_CELLS: usize = 5;
pub const STAT_CELL_WIDTH_PX: f32 = 8.0;
pub const STAT_CELL_HEIGHT_PX: f32 = 8.0;
pub const STAT_CELL_GAP_PX: f32 = 1.0;
pub const INSPECTION_NUMBER_WIDTH_PX: f32 = 48.0;
pub const INSPECTION_SHA_WIDTH_PX: f32 = 72.0;
pub const INSPECTION_DATE_WIDTH_PX: f32 = 120.0;
pub const INSPECTION_SUMMARY_WIDTH_PX: f32 = 220.0;
pub const TOGGLE_WIDTH_PX: f32 = 36.0;
pub const TOGGLE_HEIGHT_PX: f32 = 20.0;
pub const TOGGLE_KNOB_PX: f32 = 16.0;
pub const SETTINGS_TREE_WIDTH_PX: f32 = 220.0;
pub const SETTINGS_CONTROL_WIDTH_PX: f32 = 320.0;
pub const SETTINGS_PAGE_MAX_WIDTH_PX: f32 = 880.0;
pub const SETTINGS_TEXT_MIN_HEIGHT_PX: f32 = 28.0;
pub const MANAGEMENT_LIST_MAX_HEIGHT_PX: f32 = 220.0;
pub const STACK_PANEL_MAX_HEIGHT_PX: f32 = 420.0;
pub const PURGE_PANEL_MAX_HEIGHT_PX: f32 = 520.0;

pub const PURGE_FIELD_MIN_HEIGHT_PX: f32 = 72.0;
pub const CONTEXT_MENU_WIDTH_PX: f32 = 360.0;
pub const INSIGHTS_CELL_PX: f32 = 12.0;
pub const INSIGHTS_CELL_GAP_PX: f32 = 2.0;
pub const INSIGHTS_PUNCH_CELL_PX: f32 = 20.0;
pub const INSIGHTS_PUNCH_MIN_RADIUS_PX: f32 = 3.0;
pub const INSIGHTS_PUNCH_MAX_RADIUS_PX: f32 = 10.0;
pub const INSIGHTS_PUNCH_MIN_OPACITY: f32 = 0.35;
pub const INSIGHTS_BAR_AREA_HEIGHT_PX: f32 = 96.0;
pub const INSIGHTS_BAR_WIDTH_PX: f32 = 8.0;
pub const INSIGHTS_BAR_GAP_PX: f32 = 2.0;
pub const INSIGHTS_PANEL_MAX_HEIGHT_PX: f32 = 520.0;
pub const INSIGHTS_HEAT_OPACITY: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
pub const INSIGHTS_FIELD_WIDTH_PX: f32 = 150.0;
pub const CI_TREND_BAR_WIDTH_PX: f32 = 6.0;
pub const CI_TREND_BAR_HEIGHT_PX: f32 = 24.0;
pub const CI_TREND_BAR_GAP_PX: f32 = 2.0;
pub const CI_NAME_WIDTH_PX: f32 = 220.0;
pub const CI_COLUMN_WIDTH_PX: f32 = 120.0;
