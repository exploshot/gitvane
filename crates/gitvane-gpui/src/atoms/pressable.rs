use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Stateful, Window};

use crate::theme;

pub type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

pub fn pressable(
    element: Div,
    id: impl Into<ElementId>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    element
        .id(id)
        .when(enabled, |element| element.cursor_pointer().on_click(on_click))
        .when(!enabled, |element| element.opacity(theme::DISABLED_OPACITY))
}
