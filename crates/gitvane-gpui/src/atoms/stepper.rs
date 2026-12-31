use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{ClickHandler, FocusWire, IconButtonKind, IconName, icon_button};
use crate::copy;
use crate::element_ids::{SETTING_CONTROL_DECREASE, SETTING_CONTROL_INCREASE, setting_control_id};

fn step(
    key: &str,
    slug: &str,
    glyph: IconName,
    label: impl Into<SharedString>,
    focus: Option<FocusWire<'_>>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let id = setting_control_id(key, slug);
    let enabled = on_click.is_some();
    let control = icon_button(id.clone(), glyph, label, IconButtonKind::Compact, on_click);
    match focus {
        Some((ring, cx)) if enabled => ring.wrap(control, &id, cx),
        _ => control,
    }
}

pub fn stepper(
    key: &str,
    field: impl IntoElement,
    focus: Option<FocusWire<'_>>,
    (on_decrease, on_increase): (Option<ClickHandler>, Option<ClickHandler>),
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(step(
            key,
            SETTING_CONTROL_DECREASE,
            IconName::Minus,
            copy::STEPPER_DECREASE,
            focus,
            on_decrease,
        ))
        .child(field)
        .child(step(
            key,
            SETTING_CONTROL_INCREASE,
            IconName::Plus,
            copy::STEPPER_INCREASE,
            focus,
            on_increase,
        ))
}
