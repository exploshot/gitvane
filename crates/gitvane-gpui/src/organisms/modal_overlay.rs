use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, SharedString, Stateful, Window, deferred, div, px, rgb,
};
use gpui_base::v_flex;

use super::confirmation_card;
use crate::atoms::{ClickHandler, text_input};
use crate::element_ids::KEY_ESCAPE;
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::molecules::empty_state;
use crate::shortcuts::{FocusNext, FocusPrev};
use crate::theme;

fn backdrop() -> Div {
    div().absolute().top_0().left_0().size_full().occlude().flex().items_center().justify_center()
}

pub fn modal_frame(content: Div) -> Div {
    modal_frame_sized(content, theme::CONFIRM_MODAL_WIDTH_PX)
}

pub fn scrim_modal(content: Div) -> AnyElement {
    deferred(modal_frame(content).bg(theme::MODAL_SCRIM.rgba())).with_priority(1).into_any_element()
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

const SHELL_PRIORITY: usize = 1;

pub struct ModalShell<'a> {
    pub selector: &'static str,
    pub width_px: f32,
    pub height_px: f32,
    pub focus: &'a FocusHandle,
}

pub struct ModalSections {
    pub header: Div,
    pub toolbar: Div,
    pub body: Div,
    pub footer: Div,
}

pub fn modal_shell(
    shell: &ModalShell<'_>,
    sections: ModalSections,
    on_escape: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let palette = theme::palette();
    let selector = shell.selector;
    let panel = v_flex()
        .debug_selector(move || selector.to_owned())
        .h(px(shell.height_px))
        .max_h_full()
        .overflow_hidden()
        .rounded(px(theme::RADIUS_LG_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .child(sections.header)
        .child(sections.toolbar)
        .child(sections.body)
        .child(sections.footer);
    deferred(
        modal_frame_sized(panel, shell.width_px)
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(shell.focus)
            .on_escape(on_escape),
    )
    .with_priority(SHELL_PRIORITY)
    .into_any_element()
}

pub fn modal_bar() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
}

pub fn modal_find_bar(
    id: &'static str,
    query: &str,
    placeholder: &'static str,
    on_edit: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Div {
    modal_bar().child(div().w(px(theme::CHECK_LOG_FIND_WIDTH_PX)).flex_none().child(text_input(
        id,
        query,
        placeholder,
        on_edit,
    )))
}

pub fn modal_confirmation(
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    div().p_3().border_b_1().border_color(rgb(theme::palette().border)).child(confirmation_card(
        text,
        consequence,
        on_confirm,
        on_cancel,
    ))
}

pub fn modal_empty(line: impl Into<SharedString>, selector: &'static str) -> Div {
    v_flex().flex_1().min_h_0().p_3().child(empty_state(line, None, selector))
}

pub fn modal_outline(id: &'static str) -> Stateful<Div> {
    let palette = theme::palette();
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::CHECK_LOG_OUTLINE_WIDTH_PX))
        .py_2()
        .overflow_y_scroll()
        .border_r_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
}

pub fn modal_footer() -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_1()
        .border_t_1()
        .border_color(rgb(palette.border))
        .text_size(px(theme::CHECK_LOG_FOOTER_TEXT_PX))
        .text_color(rgb(palette.text_faint))
}
