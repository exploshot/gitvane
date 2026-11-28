use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, ElementId, SharedString, Stateful, Window, div};

use crate::atoms::{ButtonKind, button};
use crate::element_ids::{MULTIPLAN_ROW_OPEN_PREFIX, prefixed_id};
use crate::model::MultiplanRowView;
use crate::molecules::multiplan_row;

pub fn multiplan_board_row(
    row: &MultiplanRowView,
    action: &'static str,
    id: impl Into<ElementId>,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let on_open = Rc::new(on_open);
    let on_button = Rc::clone(&on_open);
    div()
        .id(prefixed_id(MULTIPLAN_ROW_OPEN_PREFIX, &row.id))
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .on_click(move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_open(event, window, cx)
        })
        .child(multiplan_row(row, 1.0).flex_1().min_w_0())
        .child(button(
            ButtonKind::Secondary,
            id,
            SharedString::from(action),
            true,
            Box::new(move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                on_button(event, window, cx);
            }),
        ))
}
