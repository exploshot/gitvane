use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, ElementId, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{
    RevealPhase, RevealSide, TooltipExt, crossfade, hover_wash, pressable, status_code,
};
use crate::copy;
use crate::element_ids::{CHANGED_FILE_STATS_SELECTOR, CHANGED_FILE_STATUS_SELECTOR};
use crate::model::{FileEntry, FileStats};
use crate::theme::{self, Tint};

const ACTION_REVEAL_ANIMATION: &str = "changed-file-action-reveal";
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

pub struct RowReveal {
    pub phase: RevealPhase,
    pub action: Rc<dyn Fn() -> AnyElement>,
}

fn stats_cell(file: &FileEntry, reveal: Option<&RowReveal>) -> Option<Stateful<gpui::Div>> {
    let cells = file_stat_cells(file.stats);
    let stats_visible = reveal.is_none_or(|reveal| reveal.phase == RevealPhase::Hidden);
    (!cells.is_empty()).then(|| {
        div()
            .id(STATS_TOOLTIP_ID)
            .debug_selector(|| CHANGED_FILE_STATS_SELECTOR.to_owned())
            .when(stats_visible, |cell| {
                cell.when_some(stats_tooltip(file), |cell, reason| cell.hint(reason))
            })
            .flex()
            .flex_none()
            .gap(px(theme::FILE_ROW_GAP_PX))
            .children(cells.into_iter().map(|(text, color)| meta(text, color)))
    })
}

fn trailing_slot(
    file: &FileEntry,
    reveal: Option<RowReveal>,
    row_id: &ElementId,
) -> Option<gpui::Div> {
    let stats = stats_cell(file, reveal.as_ref());
    (stats.is_some() || reveal.is_some()).then(|| {
        let slot = div().relative().flex().flex_none().items_center().justify_center();
        let Some(RowReveal { phase, action }) = reveal else {
            return slot.children(stats);
        };
        let shell = div().absolute().size_full().flex().items_center().justify_center();
        slot.min_w(px(theme::WORKING_ROW_ACTION_PX))
            .children(stats.map(|stats| {
                crossfade(
                    stats,
                    ElementId::from((row_id.clone(), STATS_FADE_ANIMATION)),
                    phase,
                    RevealSide::Stats,
                    |stats, opacity| stats.opacity(opacity),
                )
            }))
            .children((phase != RevealPhase::Hidden).then(|| {
                crossfade(
                    shell,
                    ElementId::from((row_id.clone(), ACTION_REVEAL_ANIMATION)),
                    phase,
                    RevealSide::Action,
                    move |shell, opacity| {
                        shell.opacity(opacity).when(opacity > 0.0, |shell| shell.child(action()))
                    },
                )
            }))
    })
}

pub fn changed_file_row(
    id: impl Into<ElementId>,
    label: SharedString,
    depth: usize,
    file: &FileEntry,
    selected: bool,
    reveal: Option<RowReveal>,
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
            .children(trailing_slot(file, reveal, &row_id)),
        row_id,
        true,
        on_click,
    );
    if selected { row } else { hover_wash(row) }
}
