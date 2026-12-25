use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, div, px};

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{ActionHandler, action_click, edit_action, secondary_button, text_input};
use crate::copy;
use crate::molecules::labeled_input;
use crate::theme;

#[derive(Debug, Clone, Copy)]
pub struct NamePromptIds {
    pub title: &'static str,
    pub selector: &'static str,
    pub input: &'static str,
    pub submit: &'static str,
    pub cancel: &'static str,
}

pub fn name_prompt<A: Clone + 'static>(
    ids: NamePromptIds,
    text: &str,
    focus: &FocusHandle,
    handler: &ActionHandler<A>,
    on_edit: impl Fn(String) -> A + 'static,
    (submit, cancel): (A, A),
) -> AnyElement {
    let input =
        text_input(ids.input, text, copy::SAVED_NAME_PLACEHOLDER, edit_action(handler, on_edit))
            .on_enter_action(handler, submit.clone())
            .autofocus(true);
    form_dialog(
        FormDialog {
            selector: ids.selector,
            title: ids.title,
            body: div().child(
                div().h(px(theme::SAVED_NAME_BODY_HEIGHT_PX)).child(
                    labeled_input(copy::SAVED_NAME_LABEL, input)
                        .debug_selector(move || ids.input.to_owned()),
                ),
            ),
            submit: secondary_button(ids.submit, copy::SAVED_SAVE, action_click(handler, submit)),
            cancel: secondary_button(
                ids.cancel,
                copy::CANCEL,
                action_click(handler, cancel.clone()),
            ),
        },
        focus,
        handler,
        cancel,
    )
}
