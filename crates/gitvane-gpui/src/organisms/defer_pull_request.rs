use gpui::{AnyElement, FocusHandle, prelude::*};

use super::modal_overlay::{FormDialog, held_form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, press,
    secondary_button, text_input,
};
use gitvane_core::pull_request_deferrals::format_defer_minutes;

use crate::copy;
use crate::element_ids::{
    PR_DEFER_CANCEL_ID, PR_DEFER_INPUT_ID, PR_DEFER_PROMPT_SELECTOR, PR_DEFER_SUBMIT_ID,
    pr_defer_preset_id,
};
use crate::model::{DEFER_PRESET_MINUTES, DeferAction, DeferPrompt};
use crate::molecules::content_layout as layout;
use crate::molecules::labeled_input;
use crate::theme;

pub fn defer_pull_request_modal(
    prompt: &DeferPrompt,
    handler: &ActionHandler<DeferAction>,
    focus: &FocusHandle,
) -> AnyElement {
    let input = text_input(
        PR_DEFER_INPUT_ID,
        &prompt.text,
        copy::PR_DEFER_PLACEHOLDER,
        edit_action(handler, DeferAction::Edit),
    )
    .on_enter_action(handler, DeferAction::Submit)
    .autofocus(true);
    let presets = DEFER_PRESET_MINUTES.iter().map(|minutes| {
        secondary_button(
            pr_defer_preset_id(*minutes),
            format_defer_minutes(*minutes),
            action_click(handler, DeferAction::Preset(*minutes)),
        )
    });
    let dialog = FormDialog {
        selector: PR_DEFER_PROMPT_SELECTOR,
        title: copy::PR_DEFER_TITLE,
        body: layout::column(layout::NORMAL)
            .child(muted_text(copy::pr_defer_prompt_subject(&prompt.reference)))
            .child(layout::wrap(layout::NORMAL).children(presets))
            .child(labeled_input(copy::PR_DEFER_LABEL, input)),
        cancel: secondary_button(
            PR_DEFER_CANCEL_ID,
            copy::CANCEL,
            action_click(handler, DeferAction::Cancel),
        ),
        submit: button(
            ButtonKind::Primary,
            PR_DEFER_SUBMIT_ID,
            copy::PR_DEFER_CONFIRM,
            press(action_click(handler, DeferAction::Submit)),
        ),
    };
    let width = theme::CONFIRM_MODAL_WIDTH_PX;
    held_form_dialog(dialog, width, focus, handler, DeferAction::Cancel)
}
