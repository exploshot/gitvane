use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, deferred, div};

use super::modal_frame;
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, dialog_actions, dialog_panel, edit_action,
    muted_text, press, secondary_button, section_title, text_input,
};
use gitvane_core::pull_request_deferrals::format_defer_minutes;

use crate::copy;
use crate::element_ids::{
    PR_DEFER_CANCEL_ID, PR_DEFER_INPUT_ID, PR_DEFER_PROMPT_SELECTOR, PR_DEFER_SUBMIT_ID,
    pr_defer_preset_id,
};
use crate::model::{DEFER_PRESET_MINUTES, DeferAction, DeferPrompt};
use crate::molecules::{FocusTrap, labeled_input};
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
    let actions = dialog_actions(
        secondary_button(
            PR_DEFER_CANCEL_ID,
            copy::CANCEL,
            action_click(handler, DeferAction::Cancel),
        ),
        button(
            ButtonKind::Primary,
            PR_DEFER_SUBMIT_ID,
            copy::PR_DEFER_CONFIRM,
            press(action_click(handler, DeferAction::Submit)),
        ),
    );
    let on_cancel = Rc::clone(handler);
    let panel = dialog_panel(theme::palette().border)
        .debug_selector(|| PR_DEFER_PROMPT_SELECTOR.to_owned())
        .child(section_title(copy::PR_DEFER_TITLE))
        .child(muted_text(copy::pr_defer_prompt_subject(&prompt.reference)))
        .child(div().flex().flex_wrap().gap_2().children(presets))
        .child(labeled_input(copy::PR_DEFER_LABEL, input))
        .child(actions);
    deferred(
        modal_frame(panel)
            .bg(theme::MODAL_SCRIM.rgba())
            .trap_focus(focus)
            .on_escape(move |_, _, cx| on_cancel(DeferAction::Cancel, cx)),
    )
    .with_priority(1)
    .into_any_element()
}
