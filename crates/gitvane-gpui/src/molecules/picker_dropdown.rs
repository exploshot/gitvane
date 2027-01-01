use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, div};

use crate::atoms::{ActionHandler, action_click, secondary_button};
use crate::molecules::{DropdownAlign, dropdown_host, menu_list, open_on_arrows, reason_menu_row};
use crate::theme;

pub struct PickerRow {
    pub id: SharedString,
    pub label: SharedString,
    pub refused: Option<SharedString>,
}

pub fn picker_dropdown(
    id: SharedString,
    label: SharedString,
    rows: Option<Vec<PickerRow>>,
    on_open: &ActionHandler<bool>,
    on_pick: &ActionHandler<usize>,
) -> Div {
    let open = rows.is_some();
    let toggle = Rc::clone(on_open);
    let trigger =
        secondary_button(ElementId::from(id.clone()), label, move |_, _, cx| toggle(!open, cx))
            .truncate();
    let trigger = open_on_arrows(trigger, open, action_click(on_open, true));
    let panel = rows.map(|rows| {
        let rows = rows.into_iter().enumerate().map(|(index, row)| {
            let pick = Rc::clone(on_pick);
            reason_menu_row(row.id, row.label, row.refused, None, false, move |_, _, cx| {
                pick(index, cx)
            })
            .into_any_element()
        });
        menu_list(format!("{id}-rows"), rows.collect(), None)
    });
    let dismiss = Rc::clone(on_open);
    div().flex().min_w_0().child(
        dropdown_host(
            id,
            trigger,
            panel,
            theme::MENU_WIDTH_PX,
            DropdownAlign::Start,
            move |_, _, cx| dismiss(false, cx),
        )
        .flex_shrink_1()
        .min_w_0(),
    )
}
