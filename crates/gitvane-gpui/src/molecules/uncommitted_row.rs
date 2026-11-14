use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, px, rgb};

use shared_types::WorktreeUnavailableReason;
use workspace_runtime::graph_rows::RowRail;

use crate::atoms::{
    BadgeTone, ClickHandler, IconName, IconSize, badge, icon_sized, lane_canvas, pressable,
    text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    uncommitted_branch_selector, uncommitted_count_selector, uncommitted_counts_selector,
    uncommitted_current_selector, uncommitted_name_selector, uncommitted_open_id,
    uncommitted_open_selector, uncommitted_row_id, uncommitted_row_selector,
    uncommitted_unavailable_selector,
};
use crate::model::{
    ChangeCounts, GraphColumn, GraphColumns, GraphHover, WorktreeReadout, WorktreeRowView,
    worktree_tooltip, worktree_unavailable_line,
};
use crate::molecules::{graph_cell, graph_row_states};
use crate::theme;

const OPEN_GROUP: &str = "graph-uncommitted-group";
const REFS_TOOLTIP_ID: &str = "graph-uncommitted-path";
const NAME_TOOLTIP_ID: &str = "graph-uncommitted-worktree-name";
const UNAVAILABLE_TOOLTIP_ID: &str = "graph-uncommitted-unavailable";

struct CountEntry {
    symbol: &'static str,
    noun: &'static str,
    count: usize,
    color: u32,
    hidden_when_zero: bool,
}

fn counts_cell(path: &str, counts: ChangeCounts) -> Div {
    let palette = theme::palette();
    let entries = [
        CountEntry {
            symbol: copy::GRAPH_WIP_CONFLICTED,
            noun: copy::GRAPH_WIP_CONFLICTED_NOUN,
            count: counts.conflicted,
            color: palette.danger,
            hidden_when_zero: true,
        },
        CountEntry {
            symbol: copy::GRAPH_WIP_MODIFIED,
            noun: copy::GRAPH_WIP_MODIFIED_NOUN,
            count: counts.modified,
            color: palette.warning,
            hidden_when_zero: false,
        },
        CountEntry {
            symbol: copy::GRAPH_WIP_ADDED,
            noun: copy::GRAPH_WIP_ADDED_NOUN,
            count: counts.added,
            color: palette.success,
            hidden_when_zero: false,
        },
        CountEntry {
            symbol: copy::GRAPH_WIP_DELETED,
            noun: copy::GRAPH_WIP_DELETED_NOUN,
            count: counts.deleted,
            color: palette.danger,
            hidden_when_zero: false,
        },
    ];
    let selector = uncommitted_counts_selector(path);
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .gap(px(theme::GRAPH_WIP_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::GRAPH_WIP_TEXT_PX))
        .children(
            entries.into_iter().filter(|entry| entry.count > 0 || !entry.hidden_when_zero).map(
                |entry| {
                    let selector = uncommitted_count_selector(path, entry.symbol);
                    div()
                        .debug_selector(move || selector)
                        .id(ElementId::from(entry.symbol))
                        .text_color(rgb(entry.color))
                        .tooltip(text_tooltip(copy::graph_wip_tooltip(entry.count, entry.noun)))
                        .child(SharedString::from(copy::graph_wip_count(entry.symbol, entry.count)))
                },
            ),
        )
}

fn open_button(path: &str, pending: bool, on_open: ClickHandler) -> Stateful<Div> {
    let palette = theme::palette();
    let selector = uncommitted_open_selector(path);
    pressable(
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(theme::GRAPH_WIP_OPEN_GAP_PX))
            .text_size(px(theme::GRAPH_WIP_TEXT_PX))
            .text_color(rgb(palette.accent))
            .opacity(theme::GRAPH_WIP_OPEN_HIDDEN_OPACITY)
            .child(SharedString::from(copy::GRAPH_WIP_OPEN_WORKTREE))
            .child(icon_sized(IconName::ExternalLink, IconSize::Tiny, palette.accent)),
        uncommitted_open_id(path),
        true,
        move |event, window, cx| {
            cx.stop_propagation();
            if !pending {
                on_open(event, window, cx)
            }
        },
    )
    .when(pending, |button| button.cursor_default())
    .group_hover(OPEN_GROUP, move |hover| {
        hover.opacity(if pending {
            theme::DISABLED_OPACITY
        } else {
            theme::GRAPH_WIP_OPEN_VISIBLE_OPACITY
        })
    })
}

fn current_marker(path: &str) -> Div {
    let selector = uncommitted_current_selector(path);
    div()
        .debug_selector(move || selector)
        .truncate()
        .text_size(px(theme::GRAPH_WIP_TEXT_PX))
        .text_color(rgb(theme::palette().text_muted))
        .child(SharedString::from(copy::GRAPH_WIP_CURRENT))
}

fn unavailable_marker(path: &str, reason: Option<WorktreeUnavailableReason>) -> Stateful<Div> {
    let selector = uncommitted_unavailable_selector(path);
    let tooltip = worktree_tooltip(path, reason);
    let label = match reason {
        Some(reason) => worktree_unavailable_line(reason),
        None => copy::GRAPH_WIP_UNAVAILABLE,
    };
    div()
        .id(UNAVAILABLE_TOOLTIP_ID)
        .debug_selector(move || selector)
        .truncate()
        .text_size(px(theme::GRAPH_WIP_TEXT_PX))
        .text_color(rgb(theme::palette().warning))
        .tooltip(text_tooltip(SharedString::from(tooltip)))
        .child(SharedString::from(label))
}

pub struct UncommittedRowHandlers {
    pub select: ClickHandler,
    pub open: ClickHandler,
}

#[derive(Clone, Copy)]
pub struct UncommittedRowState<'a> {
    pub selected: bool,
    pub anchor: Option<usize>,
    pub hover: Option<&'a GraphHover>,
    pub cursor: bool,
    pub open_pending: bool,
}

fn branch_label(path: &str, branch: String) -> Div {
    let selector = uncommitted_branch_selector(path);
    div()
        .debug_selector(move || selector)
        .min_w_0()
        .truncate()
        .text_size(px(theme::GRAPH_WIP_NAME_TEXT_PX))
        .text_color(rgb(theme::palette().teal))
        .child(SharedString::from(branch))
}

pub fn uncommitted_row(
    worktree: &WorktreeRowView,
    rail: RowRail,
    state: UncommittedRowState,
    columns: &GraphColumns,
    handlers: UncommittedRowHandlers,
) -> Stateful<Div> {
    let palette = theme::palette();
    let path = worktree.path.as_str();
    let row_selector = uncommitted_row_selector(path);
    let name_selector = uncommitted_name_selector(path);
    let action = if worktree.current {
        current_marker(path).into_any_element()
    } else {
        open_button(path, state.open_pending, handlers.open).into_any_element()
    };
    let base = div()
        .debug_selector(move || row_selector)
        .group(OPEN_GROUP)
        .flex()
        .items_center()
        .w_full()
        .h(px(theme::COMMIT_ROW_HEIGHT_PX))
        .child(
            graph_cell(columns, GraphColumn::Refs, true)
                .id(REFS_TOOLTIP_ID)
                .tooltip(text_tooltip(SharedString::from(worktree.path.clone())))
                .flex()
                .items_center()
                .gap_1()
                .child(icon_sized(IconName::FolderTree, IconSize::Tiny, palette.teal))
                .children(worktree.branch.clone().map(|branch| branch_label(path, branch))),
        )
        .child(graph_cell(columns, GraphColumn::Graph, false).overflow_hidden().children(
            state.anchor.map(|anchor| {
                lane_canvas(rail, columns.width(GraphColumn::Graph), anchor, state.hover.cloned())
            }),
        ))
        .child(
            graph_cell(columns, GraphColumn::Message, true)
                .flex()
                .items_center()
                .gap(px(theme::GRAPH_WIP_GAP_PX))
                .overflow_hidden()
                .child(badge(SharedString::from(copy::GRAPH_WIP_LABEL), BadgeTone::Warning))
                .child(match worktree.readout {
                    WorktreeReadout::Counts(counts) => counts_cell(path, counts).into_any_element(),
                    WorktreeReadout::Unavailable(reason) => {
                        unavailable_marker(path, reason).into_any_element()
                    }
                })
                .child(action),
        )
        .child(
            graph_cell(columns, GraphColumn::Author, true)
                .id(NAME_TOOLTIP_ID)
                .debug_selector(move || name_selector)
                .truncate()
                .text_size(px(theme::GRAPH_WIP_NAME_TEXT_PX))
                .text_color(rgb(palette.text_muted))
                .when_some(worktree.name.clone(), |cell, name| {
                    cell.tooltip(text_tooltip(SharedString::from(name.clone())))
                        .child(SharedString::from(name))
                }),
        )
        .child(graph_cell(columns, GraphColumn::When, false))
        .child(graph_cell(columns, GraphColumn::Sha, false));
    let select = handlers.select;
    let id = uncommitted_row_id(path);
    let row = pressable(base, id, true, move |event, window, cx| select(event, window, cx));
    graph_row_states(row, state.selected, false)
        .when(state.cursor, |element| element.h_full().border_1().border_color(rgb(palette.accent)))
}
