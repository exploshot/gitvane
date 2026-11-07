use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, rgb};

use crate::atoms::pressable;
use crate::theme;

pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::BORDER))
            .bg(rgb(theme::SURFACE_RAISED))
            .text_sm()
            .child(label.into()),
        id,
        enabled,
        on_click,
    )
}

pub fn text_action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        div().text_sm().text_color(rgb(theme::ACCENT)).child(label.into()),
        id,
        enabled,
        on_click,
    )
}
