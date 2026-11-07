use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, rgb};

use crate::theme;

pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE_RAISED))
        .text_sm()
        .child(label.into())
        .when(enabled, |button| button.cursor_pointer().on_click(on_click))
        .when(!enabled, |button| button.opacity(theme::DISABLED_OPACITY))
}
