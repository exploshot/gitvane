use gpui::prelude::*;
use gpui::{AnyElement, App, FocusHandle, KeyDownEvent, Window, deferred, div};

use crate::atoms::{
    ButtonKind, SurfaceVariant, action_click, button, section_title, surface, text_input,
    text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_SUBMIT_BODY_ID, REVIEW_SUBMIT_CANCEL_ID, REVIEW_SUBMIT_CONFIRM_ID,
};
use crate::model::ReviewVerdict;
use crate::organisms::discard_confirmation::modal_frame;
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const DIALOG_PRIORITY: usize = 1;

pub struct ReviewSubmitDialog<'a> {
    pub verdict: ReviewVerdict,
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
    let submit_label =
        if dialog.submitting { copy::REVIEW_SUBMITTING } else { copy::REVIEW_SUBMIT_CONFIRM };
    let submit = button(
        ButtonKind::Primary,
        REVIEW_SUBMIT_CONFIRM_ID,
        submit_label,
        submit_enabled,
        action_click(on_action, ReviewAction::SubmitReview),
    )
    .debug_selector(|| REVIEW_SUBMIT_CONFIRM_ID.to_owned())
    .when_some(dialog.blocked.filter(|_| !dialog.submitting), |button, reason| {
        button.tooltip(text_tooltip(reason))
    });
    deferred(
        modal_frame(
            surface(SurfaceVariant::Menu)
                .gap_2()
                .child(section_title(dialog.verdict.dialog_title()))
                .child(text_input(
                    REVIEW_SUBMIT_BODY_ID,
                    dialog.body,
                    copy::REVIEW_BODY_PLACEHOLDER,
                    true,
                    theme::REVIEW_BODY_MIN_HEIGHT_PX,
                ))
                .child(div().flex().gap_2().child(submit).child(button(
                    ButtonKind::Secondary,
                    REVIEW_SUBMIT_CANCEL_ID,
                    copy::REVIEW_SUBMIT_CANCEL,
                    !dialog.submitting,
                    action_click(on_action, ReviewAction::CancelSubmit),
                ))),
        )
        .track_focus(focus)
        .key_context(TEXT_FIELD_CONTEXT)
        .on_key_down(on_key),
    )
    .with_priority(DIALOG_PRIORITY)
    .into_any_element()
}
