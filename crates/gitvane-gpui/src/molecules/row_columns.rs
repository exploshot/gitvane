use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::copy;
use crate::element_ids::{
    GRAPH_ROW_ACCENT_BAR_SELECTOR, GRAPH_ROW_CURSOR_RING_SELECTOR, RECENTS_HEADER_SELECTOR,
    column_label_selector, row_cell_selector,
};
use crate::model::{GraphColumn, GraphColumns};
use crate::theme;

const DATA_COLUMNS: [(&str, f32); 3] = [
    (copy::COLUMN_BRANCH, theme::BRANCH_WIDTH_PX),
    (copy::COLUMN_CHANGES, theme::STATUS_CELL_WIDTH_PX),
    (copy::COLUMN_SYNC, theme::STATUS_CELL_WIDTH_PX),
];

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

pub fn main_columns() -> Div {
    name_column().flex().flex_wrap().gap(px(theme::CELL_GAP_PX))
}

fn data_cells(selector: impl Fn(&str) -> String, values: [SharedString; 3]) -> Div {
    let cells = DATA_COLUMNS.into_iter().zip(values).map(|((label, width), text)| {
        let selector = selector(label);
        fixed_column(width).truncate().debug_selector(move || selector).child(text)
    });
    fixed_column(theme::DATA_SPAN_WIDTH_PX)
        .flex()
        .flex_wrap()
        .gap(px(theme::CELL_GAP_PX))
        .children(cells)
}

pub fn row_cells(path: &str, values: [impl Into<SharedString>; 3]) -> Div {
    data_cells(|label| row_cell_selector(path, label), values.map(Into::into)).text_sm()
}

pub fn column_labels() -> Div {
    let action_selector = column_label_selector(copy::COLUMN_ACTION);
    let name_selector = column_label_selector(copy::COLUMN_REPOSITORY);
    div()
        .debug_selector(|| RECENTS_HEADER_SELECTOR.to_owned())
        .flex()
        .gap(px(theme::CELL_GAP_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .border_t_1()
        .border_color(rgb(theme::palette().panel_border))
        .text_xs()
        .text_color(rgb(theme::palette().text_muted))
        .child(fixed_column(theme::ROW_LEADING_WIDTH_PX))
        .child(
            main_columns()
                .child(
                    name_column()
                        .debug_selector(move || name_selector)
                        .child(copy::COLUMN_REPOSITORY),
                )
                .child(data_cells(
                    column_label_selector,
                    DATA_COLUMNS.map(|(label, _)| label.into()),
                )),
        )
        .child(
            fixed_column(theme::ACTION_WIDTH_PX)
                .flex()
                .justify_end()
                .debug_selector(move || action_selector)
                .child(copy::COLUMN_ACTION),
        )
}
