use gitvane_core::ai_help::AiHelpRequestDetails;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, ScrollHandle, px, rgb};
use gpui_base::v_flex;
use shared_types::ai_help::AiHelpConsentState;

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion as _, TooltipExt as _, action_press, button, meta_text,
    muted_text, scrolled_rows, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    AI_HELP_CONSENT_ALLOW_ID, AI_HELP_CONSENT_FACTS_ID, AI_HELP_CONSENT_FILE_LIST_ID,
    AI_HELP_CONSENT_FILE_ROW_ID, AI_HELP_CONSENT_NOT_NOW_ID, AI_HELP_CONSENT_SELECTOR,
};
use crate::theme;

fn material_lines(details: &AiHelpRequestDetails) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    if !details.included.is_empty() {
        lines.push(copy::AI_HELP_CONSENT_INCLUDED_TITLE.to_owned());
        lines.extend(details.included.iter().cloned());
    }
    if !details.named_only.is_empty() {
        lines.push(copy::AI_HELP_CONSENT_NAMED_ONLY_TITLE.to_owned());
        lines.extend(details.named_only.iter().cloned());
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
                .map(|entry| copy::ai_help_consent_omitted_line(&entry.path, &entry.reason)),
        );
    }
    lines
}

fn material_file_list(details: &AiHelpRequestDetails, scroll: &ScrollHandle) -> Div {
    let lines = material_lines(details);
    let window =
        scrolled_rows(scroll, lines.len(), theme::sized(theme::AI_HELP_CONSENT_FILE_ROW_PX));
    let rows = window
        .clone()
        .zip(&lines[window.clone()])
        .map(|(index, line)| {
            muted_text(line.clone())
                .truncate()
                .id((AI_HELP_CONSENT_FILE_ROW_ID, index))
                .hint(line.clone())
                .into_any_element()
        })
        .collect();
    v_flex()
        .h(px(theme::AI_HELP_CONSENT_FILE_LIST_HEIGHT_PX))
        .flex_shrink_0()
        .px_2()
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(theme::palette().control_border))
        .bg(rgb(theme::palette().surface_sunken))
        .child(virtual_list(
            AI_HELP_CONSENT_FILE_LIST_ID,
            scroll,
            lines.len(),
            window,
            theme::sized(theme::AI_HELP_CONSENT_FILE_ROW_PX),
            rows,
        ))
}

pub fn ai_help_consent_dialog<A: Clone + 'static>(
    details: &AiHelpRequestDetails,
    focus: &FocusHandle,
    file_scroll: &ScrollHandle,
    on_action: &ActionHandler<A>,
    allow: A,
    not_now: A,
) -> AnyElement {
    let title = match details.consent {
        AiHelpConsentState::NeedsConsent => copy::AI_HELP_CONSENT_MODAL_TITLE,
        _ => copy::AI_HELP_SIZE_MODAL_TITLE,
    };
    let already_allowed = matches!(details.consent, AiHelpConsentState::Granted);
    let asks_consent = matches!(details.consent, AiHelpConsentState::NeedsConsent);
    let covers = asks_consent.then(|| details.function.consent_scope().asked());
    let facts = v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .children(covers.map(muted_text))
        .children(copy::ai_help_consent_request_lines(details).map(muted_text))
        .child(meta_text(copy::ai_help_consent_size_line(
            details.request_bytes,
            details.estimated_tokens,
        )))
        .children(already_allowed.then(|| muted_text(copy::AI_HELP_CONSENT_ALREADY_GRANTED)))
        .scroll_y(AI_HELP_CONSENT_FACTS_ID);
    let body = v_flex()
        .child(v_flex().h(px(theme::AI_HELP_CONSENT_FACTS_HEIGHT_PX)).flex_shrink_0().child(facts))
        .child(material_file_list(details, file_scroll));
    form_dialog(
        FormDialog {
            selector: AI_HELP_CONSENT_SELECTOR,
            title,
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
