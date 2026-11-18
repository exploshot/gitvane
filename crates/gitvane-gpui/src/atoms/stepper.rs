use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div};

use crate::atoms::{ButtonKind, button};
use crate::copy;
use crate::element_ids::setting_control_id;

pub fn stepper(
    key: &str,
    field: impl IntoElement,
    can_decrease: bool,
    can_increase: bool,
    on_decrease: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_increase: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            setting_control_id(key, copy::STEPPER_DECREASE),
            copy::STEPPER_DECREASE,
            can_decrease,
            on_decrease,
        ))
        .child(field)
        .child(button(
            ButtonKind::Secondary,
            setting_control_id(key, copy::STEPPER_INCREASE),
            copy::STEPPER_INCREASE,
            can_increase,
            on_increase,
        ))
}
