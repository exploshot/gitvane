use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Div, FontWeight, MouseButton, Pixels, SharedString, Stateful, div, px, rgb,
};
use workspace_runtime::graph_rows::RowRail;

use crate::atoms::{
    ClickHandler, HoverHandler, MouseDownHandler, lane_canvas, pressable, ref_chip, ref_count_pill,
};
use crate::copy;
use crate::element_ids::{
    commit_overflow_id, commit_overflow_selector, commit_ref_chip_selector, commit_row_id,
    commit_row_selector,
};
use crate::model::times::relative_short;
use crate::model::{CommitRowView, GraphColumn, GraphColumns, GraphHover, GraphRefView};
use crate::molecules::{graph_cell, graph_row_states, popover_host};
use crate::theme;

pub struct CommitRowHandlers {
    pub select: ClickHandler,
    pub overflow: ClickHandler,
    pub hover: HoverHandler,
    pub context: MouseDownHandler,
    pub focus: HoverHandler,
}

fn chip(sha: &str, row: &GraphRefView) -> Div {
    let selector = commit_ref_chip_selector(sha);
    ref_chip(SharedString::from(row.chip_label()), row.tone, row.kind)
        .debug_selector(move || selector)
}

fn overflow_trigger(
    sha: &str,
    hidden: usize,
    on_click: ClickHandler,
    on_hover: HoverHandler,
) -> Stateful<Div> {
    let selector = commit_overflow_selector(sha);
    pressable(
        ref_count_pill(SharedString::from(copy::ref_overflow(hidden)))
            .debug_selector(move || selector),
        commit_overflow_id(sha),
        true,
        move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx)
        },
    )
    .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
}

fn text_cell(cell: Div, size: f32, color: u32, text: impl Into<SharedString>) -> Div {
    cell.truncate().text_size(px(size)).text_color(rgb(color)).child(text.into())
}

pub fn message_text(cell: Div, summary: impl Into<SharedString>, selected: bool) -> Div {
    let weight = if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM };
    cell.truncate()
        .text_size(px(theme::GRAPH_MESSAGE_TEXT_PX))
        .font_weight(weight)
        .child(summary.into())
}

pub fn author_text(cell: Div, author: impl Into<SharedString>) -> Div {
    text_cell(cell, theme::GRAPH_AUTHOR_TEXT_PX, theme::palette().text_secondary, author)
}

pub fn when_text(cell: Div, when: impl Into<SharedString>) -> Div {
    text_cell(cell, theme::GRAPH_WHEN_TEXT_PX, theme::palette().text_muted, when)
}

pub fn sha_text(cell: Div, sha: impl Into<SharedString>, selected: bool) -> Div {
    let palette = theme::palette();
    let color = if selected { palette.accent } else { palette.text_muted };
    text_cell(cell, theme::GRAPH_SHA_TEXT_PX, color, sha).font_family(theme::MONO_FONT_FAMILY)
}

#[derive(Debug, Clone, Copy)]
pub struct CommitRowState<'a> {
    pub hover: Option<&'a GraphHover>,
    pub selected: bool,
    pub member: bool,
    pub cursor: bool,
    pub now: i64,
}

pub fn commit_row(
    view: &CommitRowView,
    rail: RowRail,
    state: CommitRowState<'_>,
    columns: &GraphColumns,
    menu: Option<AnyElement>,
    handlers: CommitRowHandlers,
) -> Stateful<Div> {
    let CommitRowState { hover, selected, member, cursor, now } = state;
    let selector = commit_row_selector(&view.sha);
    let shown = view.refs.iter().take(theme::REF_CHIP_LIMIT).map(|row| chip(&view.sha, row));
    let hidden = view.refs.len().saturating_sub(theme::REF_CHIP_LIMIT);
    let overflow = (hidden > 0).then(|| {
        popover_host(
            overflow_trigger(&view.sha, hidden, handlers.overflow, handlers.hover),
            menu,
            Rc::new(Cell::new(Bounds::<Pixels>::default())),
            theme::GRAPH_MENU_WIDTH_PX,
        )
    });
    let palette = theme::palette();
    let base = div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .size_full()
        .on_mouse_down(MouseButton::Right, handlers.context)
        .child(
            graph_cell(columns, GraphColumn::Refs, true)
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div().flex().items_center().gap_1().min_w_0().overflow_hidden().children(shown),
                )
                .children(overflow),
        )
        .child(graph_cell(columns, GraphColumn::Graph, false).overflow_hidden().child(lane_canvas(
            rail,
            columns.width(GraphColumn::Graph),
            view.index,
            hover.cloned(),
        )))
        .child(message_text(
            graph_cell(columns, GraphColumn::Message, true),
            SharedString::from(view.summary.clone()),
            selected,
        ))
        .child(author_text(
            graph_cell(columns, GraphColumn::Author, true),
            SharedString::from(view.author.clone()),
        ))
        .child(when_text(
            graph_cell(columns, GraphColumn::When, true),
            SharedString::from(relative_short(view.timestamp, now)),
        ))
        .child(sha_text(
            graph_cell(columns, GraphColumn::Sha, true),
            SharedString::from(view.short.clone()),
            selected,
        ));
    let select = handlers.select;
    let focus = handlers.focus;
    graph_row_states(
        pressable(base, commit_row_id(&view.sha), true, move |event, window, cx| {
            select(event, window, cx)
        }),
        selected,
        member,
    )
    .h_full()
    .when(cursor, |element| element.border_1().border_color(rgb(palette.accent)))
    .on_hover(move |hovered, window, cx| focus(hovered, window, cx))
}
