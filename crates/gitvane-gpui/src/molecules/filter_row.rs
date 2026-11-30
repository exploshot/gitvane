use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Window, div};

use crate::atoms::{tab_pill, text_action};

pub fn filter_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    tab_pill(div().child(text_action(id, label, true, on_click)), selected)
}
