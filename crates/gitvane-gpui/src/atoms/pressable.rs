use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, ElementId, FocusHandle, MouseButton, MouseDownEvent, MouseMoveEvent,
    Role, SharedString, Stateful, Window, rgb,
};

use crate::element_ids::{KEY_ENTER, KEY_SPACE};
use crate::theme;

pub type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub type SharedClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub type MouseDownHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;
pub type HoverHandler = Box<dyn Fn(&bool, &mut Window, &mut App)>;
pub type MoveHandler = Box<dyn Fn(&MouseMoveEvent, &mut Window, &mut App)>;
pub type ActionHandler<A> = Rc<dyn Fn(A, &mut App)>;

pub fn pressable(
    element: Div,
    id: impl Into<ElementId>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let element = element.id(id);
    match on_click {
        Some(handler) => element.cursor_pointer().on_click(handler),
        None => element.opacity(theme::DISABLED_OPACITY),
    }
}

pub fn press(
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<ClickHandler> {
    Some(Box::new(handler))
}

pub fn press_if(
    enabled: bool,
    handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<ClickHandler> {
    enabled.then(|| Box::new(handler) as ClickHandler)
}

pub fn named(element: Stateful<Div>, role: Role, name: impl Into<SharedString>) -> Stateful<Div> {
    element.role(role).aria_label(name)
}

pub fn control(
    element: Div,
    id: impl Into<ElementId>,
    role: Role,
    name: impl Into<SharedString>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let enabled = on_click.is_some();
    named(pressable(element, id, on_click), role, name).when(enabled, keyboard_row)
}

pub fn action_click<A: Clone + 'static>(
    handler: &ActionHandler<A>,
    action: A,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |_, _, cx| handler(action.clone(), cx)
}

pub fn action_press<A: Clone + 'static>(
    handler: &ActionHandler<A>,
    action: A,
) -> Option<ClickHandler> {
    press(action_click(handler, action))
}

pub fn action_press_if<A: Clone + 'static>(
    enabled: bool,
    handler: &ActionHandler<A>,
    action: A,
) -> Option<ClickHandler> {
    press_if(enabled, action_click(handler, action))
}

pub fn control_chrome(button: Stateful<Div>, enabled: bool) -> Stateful<Div> {
    let palette = theme::palette();
    button.when(enabled, |button| {
        button
            .hover(|hover| hover.bg(rgb(palette.wash_hover)))
            .active(|pressed| pressed.bg(palette.accent_bg.rgba()))
    })
}

pub fn focus_ring(button: Stateful<Div>, focus: &FocusHandle) -> Stateful<Div> {
    own_activation(button.track_focus(focus))
        .focus_visible(|style| style.shadow(vec![theme::focus_ring_shadow()]))
}

pub fn keyboard_row(row: Stateful<Div>) -> Stateful<Div> {
    tab_reachable(row).on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

pub fn tab_reachable(button: Stateful<Div>) -> Stateful<Div> {
    focus_stop(own_activation(button))
}

fn own_activation(button: Stateful<Div>) -> Stateful<Div> {
    button.on_key_down(|event, _, cx| {
        let stroke = &event.keystroke;
        let activates = matches!(stroke.key.as_str(), KEY_ENTER | KEY_SPACE);
        if activates && !stroke.modifiers.modified() {
            cx.stop_propagation();
        }
    })
}

pub fn focus_stop(element: Stateful<Div>) -> Stateful<Div> {
    element
        .focusable()
        .tab_stop(true)
        .focus_visible(|style| style.shadow(vec![theme::focus_ring_shadow()]))
}

pub type FocusWire<'a> = (&'a FocusRing, &'a App);

#[derive(Default)]
pub struct FocusRing {
    handles: RefCell<HashMap<SharedString, FocusHandle>>,
}

impl FocusRing {
    pub fn handle(&self, id: &SharedString, cx: &App) -> FocusHandle {
        self.handles
            .borrow_mut()
            .entry(id.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub fn wrap(&self, button: Stateful<Div>, id: &SharedString, cx: &App) -> Stateful<Div> {
        let handle = self.handle(id, cx);
        focus_ring(button, &handle)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&handle, cx))
    }

    pub fn wrap_static(&self, button: Stateful<Div>, id: &'static str, cx: &App) -> Stateful<Div> {
        self.wrap(button, &SharedString::from(id), cx)
    }
}
