use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Axis, Div, FontWeight, MouseDownEvent, SharedString, div, px, rgb};

use crate::atoms::{IconButtonKind, IconName, icon_button, press, split_pane_handle};
use crate::copy;
use crate::element_ids::{GRAPH_HEADER_SELECTOR, GRAPH_INSIGHTS_TOGGLE_ID, graph_column_handle_id};
use crate::model::{GraphColumn, GraphColumns};
use crate::molecules::graph_cell;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColumnGesture {
    Begin(f32),
    Reset,
}

pub type ColumnGestureHandler = Rc<dyn Fn(GraphColumn, ColumnGesture, &mut App)>;
pub type InsightsToggleAction = Rc<dyn Fn(&mut App)>;

pub struct InsightsToggle<'a> {
    pub pressed: bool,
    pub on_toggle: &'a InsightsToggleAction,
}

fn insights_button(toggle: &InsightsToggle) -> Div {
    let action = Rc::clone(toggle.on_toggle);
    let label = if toggle.pressed { copy::GRAPH_INSIGHTS_HIDE } else { copy::GRAPH_INSIGHTS_SHOW };
    let button = icon_button(
        GRAPH_INSIGHTS_TOGGLE_ID,
        IconName::Clock,
        label,
        IconButtonKind::Toggle { pressed: toggle.pressed },
        press(move |_, _, cx| action(cx)),
    )
    .size(px(theme::sized(theme::CONTROL_H_SM_PX)));
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right(px(theme::GRAPH_INSIGHTS_TOGGLE_INSET_PX))
        .flex()
        .items_center()
        .child(button)
}

fn column_cell(
    columns: &GraphColumns,
    column: GraphColumn,
    on_begin: &ColumnGestureHandler,
) -> Div {
    let width = columns.width(column);
    let cell = graph_cell(columns, column, true).relative().flex().items_center();
    if width <= 0.0 {
        return cell;
    }
    let begin = Rc::clone(on_begin);
    let reset = Rc::clone(on_begin);
    let handle = split_pane_handle(
        graph_column_handle_id(column.label()),
        columns.dragging() == Some(column),
        Axis::Horizontal,
        move |event: &MouseDownEvent, _, cx| {
            begin(column, ColumnGesture::Begin(f32::from(event.position.x)), cx)
        },
        move |_, _, cx| reset(column, ColumnGesture::Reset, cx),
    );
    cell.child(div().min_w_0().truncate().child(SharedString::from(column.label())))
        .child(div().absolute().top_0().right_0().h_full().child(handle))
}

pub fn graph_column_header(
    columns: &GraphColumns,
    on_begin: &ColumnGestureHandler,
    toggle: Option<&InsightsToggle>,
) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(|| GRAPH_HEADER_SELECTOR.to_owned())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::sized(theme::TABLE_HEADER_H_PX)))
        .bg(rgb(palette.panel_background))
        .border_b_1()
        .border_color(rgb(palette.panel_border))
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(palette.text_secondary))
        .children(GraphColumn::ALL.map(|column| column_cell(columns, column, on_begin)))
        .children(toggle.map(insights_button))
}
