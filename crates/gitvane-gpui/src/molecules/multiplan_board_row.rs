use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ButtonKind, ClickHandler, button};
use crate::model::MultiplanRowView;
use crate::molecules::multiplan_row;

pub fn multiplan_board_row(
    row: &MultiplanRowView,
    action: &'static str,
    id: impl Into<gpui::ElementId>,
    on_open: ClickHandler,
) -> Div {
    div().flex().items_center().gap_2().child(multiplan_row(row, 1.0).flex_1().min_w_0()).child(
        button(
            ButtonKind::Secondary,
            id,
            SharedString::from(action),
            true,
            move |event, window, cx| on_open(event, window, cx),
        ),
    )
}
