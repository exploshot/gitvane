use gpui::prelude::*;
use gpui::{App, ClickEvent, ElementId, SharedString, Stateful, Window, div, px, rgb, rgba};

use crate::atoms::{pressable, status_code};
use crate::copy;
use crate::model::{FileEntry, FileStats};
use crate::theme;

fn meta(text: impl Into<SharedString>, color: u32) -> gpui::Div {
    div()
        .flex_none()
        .text_size(px(theme::FILE_META_TEXT_PX))
        .text_color(rgb(color))
        .child(text.into())
}

fn counts(stats: FileStats) -> Vec<gpui::Div> {
    let palette = theme::palette();
    match stats {
        FileStats::Pending => vec![meta(copy::STATS_PENDING, palette.text_muted)],
        FileStats::Unavailable => vec![meta(copy::STATS_UNAVAILABLE, palette.text_muted)],
        FileStats::Binary => vec![meta(copy::STATS_BINARY, palette.text_muted)],
        FileStats::Ready(counts) => vec![
            meta(copy::stat_additions(counts.additions), palette.success),
            meta(copy::stat_deletions(counts.deletions), palette.danger),
        ],
    }
}

pub fn changed_file_row(
    id: impl Into<ElementId>,
    label: SharedString,
    depth: usize,
    file: &FileEntry,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    pressable(
        div()
            .flex()
            .size_full()
            .items_center()
            .gap(px(theme::FILE_ROW_GAP_PX))
            .pl(px(theme::PANEL_PADDING_X_PX + depth as f32 * theme::DETAIL_TREE_INDENT_PX))
            .pr(px(theme::PANEL_PADDING_X_PX))
            .text_size(px(theme::FILE_ROW_TEXT_PX))
            .when(selected, |row| row.bg(rgba(theme::palette().accent_bg)))
            .child(status_code(file.status))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(counts(file.stats)),
        id,
        true,
        on_click,
    )
}
