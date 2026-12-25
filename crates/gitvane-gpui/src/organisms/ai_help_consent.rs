use gitvane_core::ai_help::AiHelpRequestDetails;
use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle};
use gpui_base::v_flex;

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{ActionHandler, ButtonKind, action_press, button, meta_text, muted_text};
use crate::copy;
use crate::element_ids::{
    AI_HELP_CONSENT_ALLOW_ID, AI_HELP_CONSENT_NOT_NOW_ID, AI_HELP_CONSENT_SELECTOR,
};

fn material_lines(details: &AiHelpRequestDetails) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    if !details.included.is_empty() {
        lines.push(copy::AI_HELP_CONSENT_INCLUDED_TITLE.to_owned());
        lines.extend(details.included.iter().cloned());
    }
    if !details.shortened.is_empty() {
        lines.push(copy::AI_HELP_CONSENT_SHORTENED_TITLE.to_owned());
        lines.extend(
            details
                .shortened
                .iter()
                .map(|entry| copy::ai_help_consent_shortened_line(&entry.path, entry.reason)),
        );
    }
    if !details.omitted.is_empty() {
        lines.push(copy::AI_HELP_CONSENT_LEFT_OUT_TITLE.to_owned());
        lines.extend(
            details
                .omitted
                .iter()
                .map(|entry| copy::ai_help_consent_omitted_line(&entry.path, entry.reason)),
        );
    }
    lines
}

pub fn ai_help_consent_dialog<A: Clone + 'static>(
    details: &AiHelpRequestDetails,
    focus: &FocusHandle,
    on_action: &ActionHandler<A>,
    allow: A,
    not_now: A,
) -> AnyElement {
    let body = v_flex()
        .gap_2()
        .child(muted_text(copy::ai_help_consent_request_service(details)))
        .child(meta_text(copy::ai_help_consent_size_line(
            details.request_bytes,
            details.estimated_tokens,
        )))
        .children(material_lines(details).into_iter().map(muted_text));
    form_dialog(
        FormDialog {
            selector: AI_HELP_CONSENT_SELECTOR,
            title: copy::AI_HELP_CONSENT_MODAL_TITLE,
            body,
            cancel: button(
                ButtonKind::Secondary,
                AI_HELP_CONSENT_NOT_NOW_ID,
                copy::AI_HELP_CONSENT_NOT_NOW,
                action_press(on_action, not_now.clone()),
            ),
            submit: button(
                ButtonKind::Primary,
                AI_HELP_CONSENT_ALLOW_ID,
                copy::AI_HELP_CONSENT_ALLOW,
                action_press(on_action, allow),
            ),
        },
        focus,
        on_action,
        not_now,
    )
}
