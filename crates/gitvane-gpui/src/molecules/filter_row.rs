use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div};

use crate::atoms::{ButtonKind, button, tab_pill, text_action};

pub fn filter_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    tab_pill(div().child(text_action(id, label, true, on_click)), selected)
}

pub fn secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button(ButtonKind::Secondary, id, label, true, on_click)
}

pub fn filter_row() -> Div {
    div().flex().items_center().gap_2()
}
