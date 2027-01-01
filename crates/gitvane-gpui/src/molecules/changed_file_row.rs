use crate::molecules::content_layout as layout;
use crate::symbols;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, Role, SharedString, Stateful, Window, div, px, rgb,
};

use crate::atoms::{TooltipExt, hover_wash, named, press, pressable, reveal_spring, status_code};
use crate::copy;
use crate::element_ids::CHANGED_FILE_PATH_ID;
use crate::model::{FileEntry, FileStats};
use crate::theme::{self, Tint};
use shared_types::LfsBlobStatus;

const ACTION_REVEAL_ANIMATION: &str = "changed-file-action-reveal";
const STATS_FADE_ANIMATION: &str = "changed-file-stats-fade";
const STATS_TOOLTIP_ID: &str = "changed-file-stats-tooltip";
const PATH_SEPARATOR: char = '/';

fn meta(text: String, color: u32) -> gpui::Div {
    div()
        .flex_none()
        .font_features(theme::tabular_figures())
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .text_color(rgb(color))
        .child(SharedString::from(text))
}

pub fn file_stat_cells(stats: FileStats) -> Vec<(String, u32)> {
    let palette = theme::palette();
    match stats {
        FileStats::Absent => Vec::new(),
        FileStats::Pending => vec![(symbols::STATS_PENDING.to_owned(), palette.text_muted)],
        FileStats::Unavailable => vec![(symbols::STATS_UNAVAILABLE.to_owned(), palette.text_muted)],
        FileStats::Binary => vec![(copy::STATS_BINARY.to_owned(), palette.text_muted)],
        FileStats::Lfs(status) => {
            let (size, color) = match status {
                LfsBlobStatus::Found { size } => (size, palette.text_muted),
                LfsBlobStatus::NotDownloaded { size } => (size, palette.text_muted),
                LfsBlobStatus::Damaged { size } => (size, palette.danger),
            };
            vec![(copy::stat_lfs(size), color)]
        }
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
        FileStats::Lfs(LfsBlobStatus::NotDownloaded { .. }) => {
            Some(SharedString::from(copy::IMAGE_LFS_NOT_DOWNLOADED))
        }
        FileStats::Lfs(LfsBlobStatus::Damaged { .. }) => {
            Some(SharedString::from(copy::IMAGE_LFS_DAMAGED))
        }
        FileStats::Absent
        | FileStats::Ready(_)
        | FileStats::Binary
        | FileStats::Lfs(LfsBlobStatus::Found { .. }) => None,
    }
}

pub struct RowReveal {
    pub revealed: bool,
    pub action: Rc<dyn Fn() -> AnyElement>,
}

fn stats_cell(file: &FileEntry) -> Option<Stateful<gpui::Div>> {
    let cells = file_stat_cells(file.stats);
    (!cells.is_empty()).then(|| {
        div()
            .id(STATS_TOOLTIP_ID)
            .when_some(stats_tooltip(file), |cell, reason| cell.hint(reason))
            .flex()
            .flex_none()
            .gap(px(theme::SPACE_6_PX))
            .children(cells.into_iter().map(|(text, color)| meta(text, color)))
    })
}

fn trailing_slot(
    file: &FileEntry,
    reveal: Option<RowReveal>,
    row_id: &ElementId,
) -> Option<gpui::Div> {
    let stats = stats_cell(file);
    (stats.is_some() || reveal.is_some()).then(|| {
        let slot = layout::inline(px(theme::SPACE_6_PX)).flex_none();
        let Some(RowReveal { revealed, action }) = reveal else {
            return slot.children(stats);
        };
        let shell = div().flex().flex_none().items_center().justify_center().overflow_hidden();
        slot.children(stats.map(|stats| {
            reveal_spring(
                stats,
                ElementId::from((row_id.clone(), STATS_FADE_ANIMATION)),
                revealed,
                |stats, shown| stats.opacity(1.0 - shown),
            )
        }))
        .child(reveal_spring(
            shell,
            ElementId::from((row_id.clone(), ACTION_REVEAL_ANIMATION)),
            revealed,
            move |shell, shown| {
                shell
                    .w(px(theme::WORKING_ROW_ACTION_PX * shown))
                    .when(shown > 0.0, |shell| shell.child(action()))
            },
        ))
    })
}

pub fn path_label(id: impl Into<ElementId>, path: SharedString) -> Stateful<gpui::Div> {
    let label = div().id(id).flex().min_w_0().whitespace_nowrap();
    let Some(name_start) = path.rfind(PATH_SEPARATOR) else {
        return label.child(div().min_w_0().truncate().child(path));
    };
    let (folder, name) = path.split_at(name_start);
    label
        .child(div().min_w_0().truncate().child(SharedString::from(folder.to_owned())))
        .child(div().flex_none().max_w_full().truncate().child(SharedString::from(name.to_owned())))
        .hint(path)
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
    let name = label.clone();
    let row =
        pressable(
            layout::inline(px(theme::SPACE_6_PX))
                .size_full()
                .pl(px(theme::SPACE_16_PX + depth as f32 * theme::DETAIL_TREE_INDENT_PX))
                .pr(px(theme::SPACE_16_PX))
                .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
                .when_some(file_row_fill(selected), |row, fill| row.bg(fill.rgba()))
                .child(
                    div()
                        .w(px(theme::FILE_STATUS_COLUMN_PX))
                        .flex_none()
                        .child(status_code(file.status)),
                )
                .child(layout::flexible().font_family(theme::MONO_FONT_FAMILY).child(path_label(
                    ElementId::from((row_id.clone(), CHANGED_FILE_PATH_ID)),
                    label,
                )))
                .children(trailing_slot(file, reveal, &row_id)),
            row_id,
            press(on_click),
        );
    let row = named(row, Role::Button, name);
    if selected { row } else { hover_wash(row) }
}
