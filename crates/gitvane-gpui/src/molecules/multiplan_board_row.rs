use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div};

use crate::element_ids::MULTIPLAN_ROW_ID_SUFFIX;
use crate::atoms::{ButtonKind, ClickHandler, button, pressable};
use crate::model::MultiplanRowView;
use crate::molecules::multiplan_row;

pub fn multiplan_board_row(
    row: &MultiplanRowView,
    action: &'static str,
    id: SharedString,
    on_open: ClickHandler,
) -> Stateful<Div> {
    let on_open = Rc::new(on_open);
    let on_row = Rc::clone(&on_open);
    let row_id = SharedString::from(format!("{id}{MULTIPLAN_ROW_ID_SUFFIX}"));
    pressable(
        div().flex().items_center().gap_2(),
        row_id,
        true,
        move |event: &ClickEvent, window: &mut Window, cx: &mut App| on_row(event, window, cx),
    )
    .child(multiplan_row(row, 1.0).flex_1().min_w_0())
    .child(button(
        ButtonKind::Secondary,
        id,
        SharedString::from(action),
        true,
        Box::new(move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            on_open(event, window, cx);
        }),
    ))
}
