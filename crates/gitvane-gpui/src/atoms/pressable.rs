use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, MouseDownEvent, Stateful, Window};

use crate::theme;

pub type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub type MouseDownHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
pub type HoverHandler = Box<dyn Fn(&bool, &mut Window, &mut App)>;
pub type ActionHandler<A> = Rc<dyn Fn(A, &mut App)>;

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

pub fn action_click<A: Clone + 'static>(
    handler: &ActionHandler<A>,
    action: A,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |_, _, cx| handler(action.clone(), cx)
}
