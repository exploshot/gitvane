use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div};

use crate::atoms::{action_button, muted_text};
use crate::copy;
use crate::element_ids::setting_control_id;

pub fn stepper(
    key: &str,
    shown: impl Into<SharedString>,
    can_decrease: bool,
    can_increase: bool,
    on_decrease: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_increase: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(action_button(
            setting_control_id(key, copy::STEPPER_DECREASE),
            copy::STEPPER_DECREASE,
            can_decrease,
            on_decrease,
        ))
        .child(muted_text(shown))
        .child(action_button(
            setting_control_id(key, copy::STEPPER_INCREASE),
            copy::STEPPER_INCREASE,
            can_increase,
            on_increase,
        ))
}
