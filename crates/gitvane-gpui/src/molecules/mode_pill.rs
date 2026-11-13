use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div};

use crate::atoms::{pressable, tab_pill};

pub fn mode_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(tab_pill(div().text_xs().child(label.into()), selected), id, true, on_click)
}
