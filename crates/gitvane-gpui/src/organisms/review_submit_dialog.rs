use gpui::prelude::*;
use gpui::{AnyElement, App, FocusHandle, KeyDownEvent, Window, deferred, div};

use crate::atoms::{
    ButtonKind, SurfaceVariant, TooltipExt, action_click, button, edit_action, section_title,
    surface, text_input,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_SUBMIT_BODY_ID, REVIEW_SUBMIT_CANCEL_ID, REVIEW_SUBMIT_CONFIRM_ID,
};
use crate::organisms::discard_confirmation::modal_frame;
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::shortcuts::TEXT_FIELD_TAB_OWNER_CONTEXT;
use crate::theme;

const DIALOG_PRIORITY: usize = 1;

pub struct ReviewSubmitDialog<'a> {
    pub title: &'a str,
    pub placeholder: &'static str,
    pub confirm_label: &'static str,
    pub busy_label: &'static str,
    pub confirm: ReviewAction,
    pub cancel: ReviewAction,
    pub body: &'a str,
    pub submitting: bool,
    pub blocked: Option<&'static str>,
}

pub fn review_submit_dialog(
    dialog: &ReviewSubmitDialog<'_>,
    focus: &FocusHandle,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    on_action: &ReviewHandler,
) -> AnyElement {
    let submit_enabled = dialog.blocked.is_none() && !dialog.submitting;
    let submit_label = if dialog.submitting { dialog.busy_label } else { dialog.confirm_label };
    let submit = button(
        ButtonKind::Primary,
        REVIEW_SUBMIT_CONFIRM_ID,
        submit_label,
        submit_enabled,
        action_click(on_action, dialog.confirm.clone()),
    )
    .debug_selector(|| REVIEW_SUBMIT_CONFIRM_ID.to_owned())
    .when_some(dialog.blocked.filter(|_| !dialog.submitting), |button, reason| button.hint(reason));
    deferred(
        modal_frame(
            surface(SurfaceVariant::Menu)
                .gap_2()
                .child(section_title(dialog.title))
                .child(
                    text_input(
                        REVIEW_SUBMIT_BODY_ID,
                        dialog.body,
                        dialog.placeholder,
                        edit_action(on_action, ReviewAction::TypeBody),
                    )
                    .multiline(theme::REVIEW_BODY_MIN_HEIGHT_PX)
                    .autofocus(true),
                )
                .child(div().flex().gap_2().child(submit).child(button(
                    ButtonKind::Secondary,
                    REVIEW_SUBMIT_CANCEL_ID,
                    copy::REVIEW_SUBMIT_CANCEL,
                    !dialog.submitting,
                    action_click(on_action, dialog.cancel.clone()),
                ))),
        )
        .track_focus(focus)
        .key_context(TEXT_FIELD_TAB_OWNER_CONTEXT)
        .on_key_down(on_key),
    )
    .with_priority(DIALOG_PRIORITY)
    .into_any_element()
}
