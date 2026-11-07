use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, rgb};

use crate::theme;

pub fn filter_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let border = if active { theme::TEXT } else { theme::BORDER };
    let background = if active { theme::SURFACE_RAISED } else { theme::SURFACE };
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(background))
        .text_sm()
        .cursor_pointer()
        .child(label.into())
        .on_click(on_click)
}
