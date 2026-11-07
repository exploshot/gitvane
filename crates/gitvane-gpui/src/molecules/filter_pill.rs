use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, rgb};

use crate::atoms::action_button;
use crate::theme;

pub fn filter_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    action_button(id, label, true, on_click)
        .rounded_full()
        .when(active, |pill| pill.border_color(rgb(theme::TEXT)))
}
