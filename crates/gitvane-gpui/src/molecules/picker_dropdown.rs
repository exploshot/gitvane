use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, div, px};

use crate::atoms::{ActionHandler, ScrollRegion, press, secondary_button};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row};
use crate::theme;

pub struct PickerRow {
    pub id: SharedString,
    pub label: SharedString,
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
    let panel = rows.map(|rows| {
        gpui_base::v_flex()
            .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
            .scroll_y_fit(SharedString::from(format!("{id}-rows")))
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                let pick = Rc::clone(on_pick);
                menu_row(row.id, row.label, false, press(move |_, _, cx| pick(index, cx)))
            }))
            .into_any_element()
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
