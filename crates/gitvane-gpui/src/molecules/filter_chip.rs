use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window};

use crate::atoms::{ButtonKind, button, press, press_if};
use crate::copy;

pub fn filter_chip(
    id: impl Into<ElementId>,
    label: impl AsRef<str>,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(ButtonKind::Secondary, id, copy::pr_filter_chip(label.as_ref()), press(on_remove))
}

pub fn toggle_chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    pressed: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let kind = if pressed { ButtonKind::Pressed } else { ButtonKind::Secondary };
    button(kind, id, label, press_if(enabled || pressed, on_click))
}
