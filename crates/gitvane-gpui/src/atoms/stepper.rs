use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Stateful, Window, div};

use crate::atoms::{ButtonKind, FocusRing, button};
use crate::copy;
use crate::element_ids::setting_control_id;

pub type StepperFocus<'a> = Option<(&'a FocusRing, &'a App)>;

fn step(
    key: &str,
    label: &'static str,
    enabled: bool,
    focus: StepperFocus<'_>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = setting_control_id(key, label);
    let control = button(ButtonKind::Secondary, id.clone(), label, enabled, on_click);
    match focus {
        Some((ring, cx)) if enabled => ring.wrap(control, &id, cx),
        _ => control,
    }
}

pub fn stepper(
    key: &str,
    field: impl IntoElement,
    (can_decrease, can_increase): (bool, bool),
    focus: StepperFocus<'_>,
    on_decrease: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_increase: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(step(key, copy::STEPPER_DECREASE, can_decrease, focus, on_decrease))
        .child(field)
        .child(step(key, copy::STEPPER_INCREASE, can_increase, focus, on_increase))
}
