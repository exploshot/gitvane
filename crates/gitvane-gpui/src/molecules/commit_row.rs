use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Bounds, Div, MouseButton, Pixels, SharedString, Stateful, div, px, rgb};
use workspace_runtime::graph_rows::RowRail;

use crate::atoms::{ClickHandler, MouseDownHandler, lane_canvas, pressable, ref_chip};
use crate::copy;
use crate::element_ids::{commit_overflow_id, commit_row_id, commit_row_selector};
use crate::model::{CommitRowView, GraphColumn, GraphColumns, RefRowView};
use crate::molecules::{fixed_column, popover_host};
use crate::theme;

pub struct CommitRowHandlers {
    pub select: ClickHandler,
    pub overflow: ClickHandler,
    pub context: MouseDownHandler,
}

fn chip(row: &RefRowView) -> Div {
    ref_chip(SharedString::from(row.label.clone()), row.kind, row.current)
}

fn overflow_trigger(sha: &str, hidden: usize, on_click: ClickHandler) -> Stateful<Div> {
    pressable(
        div()
            .flex_none()
            .px_1()
            .font_family(theme::MONO_FONT_FAMILY)
            .text_xs()
            .text_color(rgb(theme::palette().text_muted)),
        commit_overflow_id(sha),
        true,
        move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx)
        },
    )
    .child(SharedString::from(copy::ref_overflow(hidden)))
}

fn text_cell(width: f32, text: impl Into<SharedString>) -> Div {
    fixed_column(width).truncate().text_color(rgb(theme::palette().text_muted)).child(text.into())
}

pub fn commit_row(
    view: &CommitRowView,
    rail: RowRail,
    selected: bool,
    member: bool,
    columns: &GraphColumns,
    menu: Option<AnyElement>,
    handlers: CommitRowHandlers,
) -> Stateful<Div> {
    let selector = commit_row_selector(&view.sha);
    let shown = view.refs.iter().take(theme::REF_CHIP_LIMIT).map(chip);
    let hidden = view.refs.len().saturating_sub(theme::REF_CHIP_LIMIT);
    let overflow = (hidden > 0).then(|| {
        popover_host(
            overflow_trigger(&view.sha, hidden, handlers.overflow),
            menu,
            Rc::new(Cell::new(Bounds::<Pixels>::default())),
            theme::GRAPH_MENU_WIDTH_PX,
        )
    });
    let base = div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_2()
        .size_full()
        .pr(px(theme::PANEL_PADDING_X_PX))
        .text_sm()
        .on_mouse_down(MouseButton::Right, handlers.context)
        .when(selected || member, |element| element.bg(rgb(theme::palette().surface_raised)))
        .when(member && !selected, |element| {
            element.border_l_2().border_color(rgb(theme::palette().accent))
        })
        .when(!view.matched, |element| element.opacity(theme::DISABLED_OPACITY))
        .child(lane_canvas(rail))
        .children(shown)
        .children(overflow)
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(view.summary.clone())))
        .child(text_cell(
            columns.width(GraphColumn::Author),
            SharedString::from(view.author.clone()),
        ))
        .child(
            fixed_column(columns.width(GraphColumn::Sha))
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(view.short.clone())),
        )
        .child(text_cell(columns.width(GraphColumn::Date), SharedString::from(view.date.clone())));
    let select = handlers.select;
    pressable(base, commit_row_id(&view.sha), true, move |event, window, cx| {
        select(event, window, cx)
    })
}
