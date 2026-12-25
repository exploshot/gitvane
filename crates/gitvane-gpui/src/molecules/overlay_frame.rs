use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    Point, RenderOnce, Stateful, Window, anchored, deferred, div, px,
};
use std::rc::Rc;

use crate::atoms::FocusRing;
use crate::element_ids::{KEY_ESCAPE, MODAL_TITLE_BAR_ID};
use crate::molecules::{
    WindowControlHandler, perform_window_control, title_bar_press, window_controls,
    window_resize_edges,
};
use crate::shortcuts::{FocusNext, FocusPrev, MODAL_CONTEXT, RedoRepository, UndoRepository};
use crate::theme;

#[derive(IntoElement)]
struct WindowCover(AnyElement);

impl RenderOnce for WindowCover {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let size = window.viewport_size();
        anchored().position(Point::default()).child(
            div()
                .relative()
                .w(size.width)
                .h(size.height)
                .child(self.0)
                .child(live_title_bar(window))
                .children(window_resize_edges(window)),
        )
    }
}

fn live_title_bar(window: &Window) -> Stateful<Div> {
    let on_window: WindowControlHandler =
        Rc::new(|action, window, _| perform_window_control(action, window));
    div()
        .id(MODAL_TITLE_BAR_ID)
        .debug_selector(|| MODAL_TITLE_BAR_ID.to_owned())
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(theme::TITLEBAR_HEIGHT_PX))
        .flex()
        .items_center()
        .justify_end()
        .pr(px(theme::SPACE_16_PX))
        .occlude()
        .on_mouse_down(MouseButton::Left, |event, window, cx| {
            title_bar_press(event, window);
            cx.stop_propagation();
        })
        .children(window_controls(window.window_decorations(), window.is_maximized(), &on_window))
}

pub fn window_layer(overlay: impl IntoElement, priority: usize) -> AnyElement {
    deferred(WindowCover(overlay.into_any_element())).with_priority(priority).into_any_element()
}

pub fn backdrop() -> Div {
    div()
        .key_context(MODAL_CONTEXT)
        .capture_action(|_: &UndoRepository, _, cx| cx.stop_propagation())
        .capture_action(|_: &RedoRepository, _, cx| cx.stop_propagation())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .pt(px(theme::TITLEBAR_HEIGHT_PX))
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::MODAL_SCRIM.rgba())
}

pub fn dismissable_overlay(
    content: impl IntoElement,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    backdrop()
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            on_dismiss(event, window, cx);
            window.prevent_default();
        })
        .child(
            gpui_base::v_flex()
                .max_h_full()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content),
        )
}

pub struct DialogFocus {
    pub trap: FocusHandle,
    pub openers: FocusRing,
    returning: Option<FocusHandle>,
    is_open: bool,
}

impl DialogFocus {
    pub fn new(cx: &mut App) -> Self {
        Self {
            trap: cx.focus_handle(),
            openers: FocusRing::default(),
            returning: None,
            is_open: false,
        }
    }

    pub fn follow(&mut self, open: bool, window: &mut Window, cx: &mut App) {
        if open && !self.is_open {
            self.returning = window.focused(cx);
        } else if !open && let Some(previous) = self.returning.take() {
            window.focus(&previous, cx);
        }
        self.is_open = open;
    }

    pub fn follow_inside(&mut self, open: bool, window: &mut Window, cx: &mut App) {
        let opening = open && !self.is_open;
        self.follow(open, window, cx);
        if opening {
            window.focus(&self.trap, cx);
        }
    }
}

fn cycle_within(
    focus: &FocusHandle,
    step: fn(&mut Window, &mut App),
    window: &mut Window,
    cx: &mut App,
) {
    for _ in 0..MAX_TRAP_STEPS {
        step(window, cx);
        if focus.contains_focused(window, cx) && !focus.is_focused(window) {
            return;
        }
    }
    window.focus(focus, cx);
}

const MAX_TRAP_STEPS: usize = 512;

pub trait FocusTrap: InteractiveElement + Sized {
    fn on_escape(self, handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_key_down(move |event, window, cx| {
            if event.keystroke.key == KEY_ESCAPE {
                handler(event, window, cx);
                cx.stop_propagation();
            }
        })
    }

    fn trap_focus(self, focus: &FocusHandle) -> Self {
        let (forward, backward) = (focus.clone(), focus.clone());
        self.track_focus(&focus.clone().tab_stop(true))
            .on_action(move |_: &FocusNext, w, cx| {
                cycle_within(&forward, Window::focus_next, w, cx)
            })
            .on_action(move |_: &FocusPrev, w, cx| {
                cycle_within(&backward, Window::focus_prev, w, cx)
            })
    }
}

impl<T: InteractiveElement + Sized> FocusTrap for T {}
