use gpui::prelude::*;
use gpui::{
    App, Div, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, Window, div, px,
};

use crate::element_ids::KEY_ESCAPE;
use crate::shortcuts::{FocusNext, FocusPrev};
use crate::theme;

fn backdrop() -> Div {
    div().absolute().top_0().left_0().size_full().occlude().flex().items_center().justify_center()
}

pub fn modal_frame(content: Div) -> Div {
    modal_frame_sized(content, theme::CONFIRM_MODAL_WIDTH_PX)
}

pub fn modal_frame_sized(content: Div, width_px: f32) -> Div {
    backdrop().child(div().w(px(width_px)).child(content))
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
            div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(content),
        )
}

fn cycle_within(
    focus: &FocusHandle,
    step: fn(&mut Window, &mut App),
    window: &mut Window,
    cx: &mut App,
) {
    step(window, cx);
    if !focus.contains_focused(window, cx) {
        window.focus(focus, cx);
    }
}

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
        let forward = focus.clone();
        let backward = focus.clone();
        self.track_focus(&focus.clone().tab_stop(true))
            .on_action(move |_: &FocusNext, window, cx| {
                cycle_within(&forward, Window::focus_next, window, cx)
            })
            .on_action(move |_: &FocusPrev, window, cx| {
                cycle_within(&backward, Window::focus_prev, window, cx)
            })
    }
}

impl<T: InteractiveElement + Sized> FocusTrap for T {}
