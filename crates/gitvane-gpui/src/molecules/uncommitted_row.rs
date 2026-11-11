use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{BadgeTone, ClickHandler, IconName, IconSize, badge, icon_sized, pressable};
use crate::copy;
use crate::element_ids::{
    UNCOMMITTED_COUNTS_SELECTOR, UNCOMMITTED_CURRENT_SELECTOR, UNCOMMITTED_NAME_SELECTOR,
    UNCOMMITTED_ROW_ID, UNCOMMITTED_ROW_SELECTOR,
};
use crate::model::{ChangeCounts, GraphColumn, GraphColumns};
use crate::molecules::{graph_cell, graph_row_states};
use crate::theme;

fn counts_cell(counts: ChangeCounts) -> Div {
    let palette = theme::palette();
    let entries = [
        (copy::GRAPH_WIP_CONFLICTED, counts.conflicted, palette.danger),
        (copy::GRAPH_WIP_MODIFIED, counts.modified, palette.warning),
        (copy::GRAPH_WIP_ADDED, counts.added, palette.success),
        (copy::GRAPH_WIP_DELETED, counts.deleted, palette.danger),
    ];
    let shown = entries
        .into_iter()
        .filter(|(symbol, count, _)| *count > 0 || *symbol != copy::GRAPH_WIP_CONFLICTED);
    div()
        .debug_selector(|| UNCOMMITTED_COUNTS_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .gap(px(theme::GRAPH_WIP_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::GRAPH_WIP_TEXT_PX))
        .children(shown.map(|(symbol, count, color)| {
            div()
                .text_color(rgb(color))
                .child(SharedString::from(copy::graph_wip_count(symbol, count)))
        }))
}

pub fn uncommitted_row(
    counts: ChangeCounts,
    name: Option<&str>,
    columns: &GraphColumns,
    selected: bool,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let palette = theme::palette();
    let base = div()
        .debug_selector(|| UNCOMMITTED_ROW_SELECTOR.to_owned())
        .flex()
        .items_center()
        .w_full()
        .h(px(theme::COMMIT_ROW_HEIGHT_PX))
        .child(
            graph_cell(columns, GraphColumn::Refs, true).flex().items_center().child(icon_sized(
                IconName::FolderTree,
                IconSize::Tiny,
                palette.teal,
            )),
        )
        .child(graph_cell(columns, GraphColumn::Graph, false))
        .child(
            graph_cell(columns, GraphColumn::Message, true)
                .flex()
                .items_center()
                .gap(px(theme::GRAPH_WIP_GAP_PX))
                .overflow_hidden()
                .child(badge(SharedString::from(copy::GRAPH_WIP_LABEL), BadgeTone::Warning))
                .child(counts_cell(counts))
                .child(
                    div()
                        .debug_selector(|| UNCOMMITTED_CURRENT_SELECTOR.to_owned())
                        .truncate()
                        .text_size(px(theme::GRAPH_WIP_TEXT_PX))
                        .text_color(rgb(palette.text_muted))
                        .child(SharedString::from(copy::GRAPH_WIP_CURRENT)),
                ),
        )
        .child(
            graph_cell(columns, GraphColumn::Author, true)
                .debug_selector(|| UNCOMMITTED_NAME_SELECTOR.to_owned())
                .truncate()
                .text_size(px(theme::GRAPH_WIP_NAME_TEXT_PX))
                .text_color(rgb(palette.text_muted))
                .children(name.map(|name| SharedString::from(name.to_owned()))),
        )
        .child(graph_cell(columns, GraphColumn::When, false))
        .child(graph_cell(columns, GraphColumn::Sha, false));
    graph_row_states(
        pressable(base, UNCOMMITTED_ROW_ID, true, move |event, window, cx| {
            on_click(event, window, cx)
        }),
        selected,
        false,
    )
}
