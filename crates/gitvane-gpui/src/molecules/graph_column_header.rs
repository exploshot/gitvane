use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Axis, Div, MouseButton, MouseDownEvent, SharedString, div, px, rgb};

use crate::atoms::split_handle;
use crate::copy;
use crate::element_ids::{
    GRAPH_HEADER_SELECTOR, graph_column_handle_id, graph_column_handle_selector,
};
use crate::model::{GraphColumn, GraphColumns};
use crate::molecules::fixed_column;
use crate::theme;

pub type ColumnDragStart = Rc<dyn Fn(GraphColumn, f32, &mut App)>;

fn column_cell(columns: &GraphColumns, column: GraphColumn, on_begin: &ColumnDragStart) -> Div {
    let begin = Rc::clone(on_begin);
    let selector = graph_column_handle_selector(column.label());
    let handle = split_handle(
        graph_column_handle_id(column.label()),
        columns.dragging() == Some(column),
        Axis::Horizontal,
    )
    .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
        begin(column, f32::from(event.position.x), cx)
    });
    div()
        .relative()
        .flex()
        .items_center()
        .h_full()
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(-theme::SPLIT_HANDLE_WIDTH_PX))
                .h_full()
                .debug_selector(move || selector)
                .child(handle),
        )
        .child(
            fixed_column(columns.width(column))
                .truncate()
                .child(SharedString::from(column.label())),
        )
}

pub fn graph_column_header(columns: &GraphColumns, on_begin: &ColumnDragStart) -> Div {
    div()
        .debug_selector(|| GRAPH_HEADER_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .h(px(theme::GRAPH_HEADER_HEIGHT_PX))
        .pr(px(theme::PANEL_PADDING_X_PX))
        .text_xs()
        .text_color(rgb(theme::palette().text_muted))
        .child(div().flex_none().w(px(theme::GRAPH_RAIL_WIDTH_PX)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SharedString::from(copy::GRAPH_COLUMN_MESSAGE)),
        )
        .children(GraphColumn::ALL.map(|column| column_cell(columns, column, on_begin)))
}
