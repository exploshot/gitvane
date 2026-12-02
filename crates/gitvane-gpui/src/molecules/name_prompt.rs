use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ActionHandler, action_click, edit_action, secondary_button, text_input};
use crate::copy;
use crate::molecules::labeled_input;

#[derive(Debug, Clone, Copy)]
pub struct NamePromptIds {
    pub selector: &'static str,
    pub input: &'static str,
    pub submit: &'static str,
    pub cancel: &'static str,
}

pub fn name_prompt<A: Clone + 'static>(
    ids: NamePromptIds,
    text: &str,
    handler: &ActionHandler<A>,
    on_edit: impl Fn(String) -> A + 'static,
    (submit, cancel): (A, A),
) -> Div {
    let input =
        text_input(ids.input, text, copy::SAVED_NAME_PLACEHOLDER, edit_action(handler, on_edit))
            .on_enter_action(handler, submit.clone())
            .autofocus(true);
    div()
        .debug_selector(move || ids.selector.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(
            labeled_input(copy::SAVED_NAME_LABEL, input)
                .debug_selector(move || ids.input.to_owned()),
        )
        .child(div().flex().gap_2().children([
            secondary_button(ids.submit, copy::SAVED_SAVE, action_click(handler, submit)),
            secondary_button(ids.cancel, copy::SAVED_CANCEL, action_click(handler, cancel)),
        ]))
}
