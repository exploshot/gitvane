use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Axis, Div, FontWeight, MouseButton, MouseDownEvent, SharedString, div, px, rgb};

use crate::atoms::split_handle;
use crate::element_ids::{
    GRAPH_HEADER_SELECTOR, graph_column_handle_id, graph_column_handle_selector,
};
use crate::model::{GraphColumn, GraphColumns};
use crate::molecules::graph_cell;
use crate::theme;

pub type ColumnDragStart = Rc<dyn Fn(GraphColumn, f32, &mut App)>;

fn column_cell(columns: &GraphColumns, column: GraphColumn, on_begin: &ColumnDragStart) -> Div {
    let width = columns.width(column);
    let cell = graph_cell(columns, column, true).relative().flex().items_center();
    if width <= 0.0 {
        return cell;
    }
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
    cell.child(div().min_w_0().truncate().child(SharedString::from(column.label()))).child(
        div().absolute().top_0().right_0().h_full().debug_selector(move || selector).child(handle),
    )
}

pub fn graph_column_header(columns: &GraphColumns, on_begin: &ColumnDragStart) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(|| GRAPH_HEADER_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::GRAPH_HEADER_HEIGHT_PX))
        .bg(rgb(palette.panel_background))
        .border_b_1()
        .border_color(rgb(palette.panel_border))
        .text_size(px(theme::GRAPH_HEADER_TEXT_PX))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette.text_secondary))
        .children(GraphColumn::ALL.map(|column| column_cell(columns, column, on_begin)))
}
