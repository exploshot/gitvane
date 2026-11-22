use gpui::prelude::*;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, ElementId, SharedString, Stateful,
    Window, div, px, rgb,
};

use crate::atoms::{TooltipExt, hover_wash, pressable, status_code};
use crate::copy;
use crate::element_ids::{CHANGED_FILE_STATS_SELECTOR, CHANGED_FILE_STATUS_SELECTOR};
use crate::model::{FileEntry, FileStats, RevealPhase};
use crate::theme::{self, Tint};

const STATS_FADE_ANIMATION: &str = "changed-file-stats-fade";
const STATS_TOOLTIP_ID: &str = "changed-file-stats-tooltip";

fn meta(text: String, color: u32) -> gpui::Div {
    div()
        .flex_none()
        .text_size(px(theme::FILE_META_TEXT_PX))
        .text_color(rgb(color))
        .child(SharedString::from(text))
}

pub fn file_stat_cells(stats: FileStats) -> Vec<(String, u32)> {
    let palette = theme::palette();
    match stats {
        FileStats::Absent => Vec::new(),
        FileStats::Pending => vec![(copy::STATS_PENDING.to_owned(), palette.text_muted)],
        FileStats::Unavailable => vec![(copy::STATS_UNAVAILABLE.to_owned(), palette.text_muted)],
        FileStats::Binary => vec![(copy::STATS_BINARY.to_owned(), palette.text_muted)],
        FileStats::Ready(counts) => vec![
            (copy::stat_additions(counts.additions), palette.success),
            (copy::stat_deletions(counts.deletions), palette.danger),
        ],
    }
}

pub fn file_row_fill(selected: bool) -> Option<Tint> {
    selected.then(|| theme::palette().accent_bg)
}

fn stats_tooltip(file: &FileEntry) -> Option<SharedString> {
    match file.stats {
        FileStats::Pending => Some(SharedString::from(copy::STATS_PENDING_REASON)),
        FileStats::Unavailable => file.stats_reason.clone(),
        FileStats::Absent | FileStats::Ready(_) | FileStats::Binary => None,
    }
}

fn stats_cell(file: &FileEntry, phase: RevealPhase, row_id: ElementId) -> Option<AnyElement> {
    let cells = file_stat_cells(file.stats);
    (!cells.is_empty()).then(|| {
        let cell = div()
            .id(STATS_TOOLTIP_ID)
            .debug_selector(|| CHANGED_FILE_STATS_SELECTOR.to_owned())
            .when_some(stats_tooltip(file), |cell, reason| cell.hint(reason))
            .flex()
            .flex_none()
            .gap(px(theme::FILE_ROW_GAP_PX))
            .children(cells.into_iter().map(|(text, color)| meta(text, color)));
        if phase.animates() {
            cell.with_animation(
                (ElementId::from((row_id, STATS_FADE_ANIMATION)), phase.animation_name()),
                Animation::new(Duration::from_millis(theme::WORKING_ACTION_REVEAL_MS)),
                move |cell, progress| cell.opacity(phase.stats_opacity(progress)),
            )
            .into_any_element()
        } else {
            cell.opacity(phase.stats_opacity(0.0)).into_any_element()
        }
    })
}

pub fn changed_file_row(
    id: impl Into<ElementId>,
    label: SharedString,
    depth: usize,
    file: &FileEntry,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    changed_file_row_revealing(id, label, depth, file, selected, RevealPhase::Hidden, on_click)
}

pub fn changed_file_row_revealing(
    id: impl Into<ElementId>,
    label: SharedString,
    depth: usize,
    file: &FileEntry,
    selected: bool,
    phase: RevealPhase,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let row_id = id.into();
    let row = pressable(
        div()
            .flex()
            .size_full()
            .items_center()
            .gap(px(theme::FILE_ROW_GAP_PX))
            .pl(px(theme::PANEL_PADDING_X_PX + depth as f32 * theme::DETAIL_TREE_INDENT_PX))
            .pr(px(theme::PANEL_PADDING_X_PX))
            .text_size(px(theme::FILE_ROW_TEXT_PX))
            .when_some(file_row_fill(selected), |row, fill| row.bg(fill.rgba()))
            .child(
                div()
                    .w(px(theme::FILE_STATUS_COLUMN_PX))
                    .flex_none()
                    .debug_selector(|| CHANGED_FILE_STATUS_SELECTOR.to_owned())
                    .child(status_code(file.status)),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(stats_cell(file, phase, row_id)),
        row_id.clone(),
        true,
        on_click,
    );
    if selected { row } else { hover_wash(row) }
}
