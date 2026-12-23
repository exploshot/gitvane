use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, IntoElement, KeyDownEvent, SharedString, Stateful, Window,
    deferred, div, px, rgb,
};
use gpui_base::v_flex;
use std::rc::Rc;

use super::confirmation_card;
use crate::atoms::{
    ActionHandler, ClickHandler, ScrollRegion, dialog_actions, dialog_panel, section_title,
    text_input,
};
use crate::element_ids::{ConfirmationIds, FORM_DIALOG_BODY_ID};
use crate::model::{ConsequenceView, ManagementConfirmation};
use crate::molecules::{FocusTrap, backdrop, dismissable_overlay, empty_state};
use crate::theme;

pub fn modal_frame(content: Div) -> Div {
    modal_frame_sized(content, theme::CONFIRM_MODAL_WIDTH_PX)
}

pub fn scrim_modal(content: Div) -> AnyElement {
    deferred(modal_frame(content).bg(theme::MODAL_SCRIM.rgba()))
        .with_priority(theme::MODAL_SHELL_PRIORITY)
        .into_any_element()
}

pub fn modal_frame_sized(content: Div, width_px: f32) -> Div {
    backdrop().child(div().w(px(width_px)).child(content))
}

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
    .with_priority(theme::MODAL_SHELL_PRIORITY)
    .into_any_element()
}

pub struct FormDialog {
    pub selector: &'static str,
    pub title: &'static str,
    pub body: Div,
    pub cancel: Stateful<Div>,
    pub submit: Stateful<Div>,
}

pub fn form_dialog<A: Clone + 'static>(
    dialog: FormDialog,
    focus: &FocusHandle,
    on_action: &ActionHandler<A>,
    close: A,
) -> AnyElement {
    let selector = dialog.selector;
    let panel = dialog_panel(theme::palette().border)
        .debug_selector(move || selector.to_owned())
        .w(px(theme::FORM_DIALOG_WIDTH_PX))
        .max_h_full()
        .overflow_hidden()
        .child(section_title(dialog.title))
        .child(
            dialog
                .body
                .gap_3()
                .min_h_0()
                .max_h(px(theme::FORM_DIALOG_BODY_MAX_HEIGHT_PX))
                .scroll_y_fit(FORM_DIALOG_BODY_ID),
        )
        .child(dialog_actions(dialog.cancel, dialog.submit));
    let (dismiss, dismissed) = (Rc::clone(on_action), close.clone());
    let escape = Rc::clone(on_action);
    deferred(
        dismissable_overlay(panel, move |_, _, cx| dismiss(dismissed.clone(), cx))
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(focus)
            .on_escape(move |_, _, cx| escape(close.clone(), cx)),
    )
    .with_priority(theme::MODAL_SHELL_PRIORITY)
    .into_any_element()
}

pub fn modal_bar() -> Div {
    layout::inline(layout::NORMAL)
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

pub fn modal_confirmation_with_ids(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    div()
        .p_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(super::consequence_confirmation(ids, text, consequence, on_confirm, on_cancel))
}

pub fn modal_empty(line: impl Into<SharedString>, selector: &'static str) -> Div {
    v_flex().flex_1().min_h_0().p_3().child(empty_state(line, None, selector))
}

pub fn modal_footer() -> Div {
    let palette = theme::palette();
    layout::inline(layout::LOOSE)
        .px_3()
        .py_1()
        .border_t_1()
        .border_color(rgb(palette.border))
        .text_size(px(theme::TYPE_CAPTION_PX))
        .text_color(rgb(palette.text_faint))
}
