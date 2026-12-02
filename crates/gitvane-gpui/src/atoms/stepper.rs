use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Stateful, Window, div};

use crate::atoms::{FocusWire, IconButtonKind, IconName, icon_button, press_if};
use crate::copy;
use crate::element_ids::setting_control_id;

fn step(
    key: &str,
    glyph: IconName,
    label: &'static str,
    enabled: bool,
    focus: Option<FocusWire<'_>>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = setting_control_id(key, label);
    let control =
        icon_button(id.clone(), glyph, label, IconButtonKind::Compact, press_if(enabled, on_click));
    match focus {
        Some((ring, cx)) if enabled => ring.wrap(control, &id, cx),
        _ => control,
    }
}

pub fn stepper(
    key: &str,
    field: impl IntoElement,
    (can_decrease, can_increase): (bool, bool),
    focus: Option<FocusWire<'_>>,
    on_decrease: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_increase: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(step(key, IconName::Minus, copy::STEPPER_DECREASE, can_decrease, focus, on_decrease))
        .child(field)
        .child(step(key, IconName::Plus, copy::STEPPER_INCREASE, can_increase, focus, on_increase))
}
