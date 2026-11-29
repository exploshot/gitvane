use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use crate::element_ids::{GRAPH_ROW_ACCENT_BAR_SELECTOR, GRAPH_ROW_CURSOR_RING_SELECTOR};
use crate::model::{GraphColumn, GraphColumns};
use crate::theme;

pub fn fixed_column(width: f32) -> Div {
    div().w(px(width)).max_w_full().flex_none()
}

pub fn faded(cell: Div, dim: bool) -> Div {
    cell.when(dim, |cell| cell.opacity(theme::GRAPH_HOVER_DIM_OPACITY))
}

pub fn graph_cell(columns: &GraphColumns, column: GraphColumn, padded: bool) -> Div {
    let width = columns.width(column);
    let cell = if columns.fills(column) {
        div().flex_1().min_w(px(column.minimum()))
    } else {
        div().w(px(width)).flex_none()
    };
    cell.when(padded && width > 0.0, |cell| cell.px(px(theme::GRAPH_CELL_PADDING_X_PX)))
        .when(width <= 0.0, |cell| cell.overflow_hidden())
}

pub fn graph_row_states(
    row: Stateful<Div>,
    selected: bool,
    member: bool,
    found: bool,
    cursor: bool,
) -> Stateful<Div> {
    let palette = theme::palette();
    row.relative()
        .border_b_1()
        .border_color(palette.row_divider.rgba())
        .when(selected, |row| {
            row.bg(palette.accent_bg.rgba()).child(
                div()
                    .debug_selector(|| GRAPH_ROW_ACCENT_BAR_SELECTOR.to_owned())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(theme::GRAPH_ROW_ACCENT_BAR_PX))
                    .bg(rgb(palette.accent)),
            )
        })
        .when(found && !selected, |row| row.bg(palette.found_bg.rgba()))
        .when(member && !selected, |row| row.bg(rgb(palette.surface)))
        .when(!selected && !member, |row| row.hover(|style| style.bg(rgb(palette.surface))))
        .when(cursor, |row| {
            row.child(
                div()
                    .debug_selector(|| GRAPH_ROW_CURSOR_RING_SELECTOR.to_owned())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .border_1()
                    .border_color(rgb(palette.accent)),
            )
        })
}

pub fn name_column() -> Div {
    div().flex_1().min_w(px(theme::NAME_MIN_WIDTH_PX))
}
