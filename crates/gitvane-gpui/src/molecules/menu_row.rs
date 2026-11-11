use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, Pixels, Point, SharedString, Stateful, Window, div, rgb,
};

use crate::atoms::pressable;
use crate::theme;

pub type ContextRequest = Rc<dyn Fn(&str, Point<Pixels>, &mut App)>;

pub fn menu_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    destructive: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let color = if destructive { theme::palette().danger } else { theme::palette().text };
    pressable(
        div().px_3().py_1().text_sm().text_color(rgb(color)).child(label.into()),
        id,
        enabled,
        on_click,
    )
}
