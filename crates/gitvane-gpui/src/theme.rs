pub const BACKGROUND: u32 = 0x0f1115;
pub const SURFACE: u32 = 0x171a21;
pub const SURFACE_RAISED: u32 = 0x1e222b;
pub const BORDER: u32 = 0x2a2f3a;
pub const TEXT: u32 = 0xe6e8ee;
pub const TEXT_MUTED: u32 = 0x8b93a5;
pub const WARNING: u32 = 0xe0a64a;
pub const DANGER: u32 = 0xe5646e;
pub const SUCCESS: u32 = 0x4fb477;

pub const RAIL_WIDTH_PX: f32 = 56.0;
pub const TITLEBAR_HEIGHT_PX: f32 = 52.0;
pub const TITLEBAR_INSET_PX: f32 = if cfg!(target_os = "macos") { 72.0 } else { 12.0 };
pub const TRAFFIC_LIGHT_X_PX: f32 = 10.0;
pub const TRAFFIC_LIGHT_Y_PX: f32 = 24.0;
pub const PANEL_BACKGROUND: u32 = 0x12141b;
pub const PANEL_BORDER: u32 = 0x1a1e27;
pub const TEXT_SECONDARY: u32 = 0x98a1b1;
pub const ACCENT: u32 = 0xad9cff;
pub const DASHBOARD_PADDING_PX: f32 = 16.0;
pub const DASHBOARD_GAP_PX: f32 = 16.0;
pub const GRID_GAP_PX: f32 = 20.0;
pub const PANEL_PADDING_X_PX: f32 = 16.0;
pub const ROW_PADDING_Y_PX: f32 = 12.0;
pub const MENU_WIDTH_PX: f32 = 200.0;
pub const TOAST_WIDTH_PX: f32 = 360.0;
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
pub const ICON_SIZE_PX: f32 = 14.0;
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
pub const TEAL: u32 = 0x2dd4bf;
pub const BLUE: u32 = 0x4c8dff;
pub const MESSAGE_POPOVER_WIDTH_PX: f32 = 512.0;
pub const MESSAGE_POPOVER_GAP_PX: f32 = 4.0;
pub const STATUS_BAR_BORDER: u32 = 0x232733;
pub const MONO_FONT_FAMILY: &str =
    if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };
pub const JOB_HISTORY_LIMIT: usize = 5;
pub const PROGRESS_TRACK_WIDTH_PX: f32 = 48.0;
pub const PROGRESS_TRACK_HEIGHT_PX: f32 = 4.0;
pub const JOBS_PANEL_WIDTH_PX: f32 = 392.0;
pub const SHORTCUTS_MODAL_WIDTH_PX: f32 = 420.0;
pub const PROFILE_WRITER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
pub const SIDEBAR_DEFAULT_WIDTH_PX: f32 = 280.0;
pub const SIDEBAR_MIN_WIDTH_PX: f32 = 200.0;
pub const SIDEBAR_MAX_WIDTH_PX: f32 = 520.0;
pub const SPLIT_HANDLE_WIDTH_PX: f32 = 4.0;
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
pub const REF_CHIP_LIMIT: usize = 3;
pub const GRAPH_MENU_MAX_HEIGHT_PX: f32 = 240.0;
pub const SHORT_SHA_LEN: usize = 7;
pub const GRAPH_MENU_WIDTH_PX: f32 = 240.0;
pub const DIFF_GUTTER_WIDTH_PX: f32 = 48.0;
pub const DIFF_ADDITION_BG: u32 = 0x14291d;
pub const DIFF_DELETION_BG: u32 = 0x2f171b;
pub const DIFF_HUNK_BG: u32 = 0x1b2030;
pub const DIFF_IMAGE_BLOCK_ROWS: usize = 8;
pub const DIFF_IMAGE_PADDING_PX: f32 = 8.0;
pub const DETAIL_HEIGHT_PX: f32 = 220.0;
pub const DETAIL_HEADER_WIDTH_PX: f32 = 380.0;
pub const DETAIL_BODY_MAX_HEIGHT_PX: f32 = 96.0;
