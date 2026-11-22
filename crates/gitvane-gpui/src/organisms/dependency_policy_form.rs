use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, rgb};
use shared_types::{PolicyKind, PolicyScope};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, caps_title, meta_text, muted_text, text_input,
    toggle,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_POLICY_ACK_ID, DEPENDENCY_POLICY_CANCEL_ID, DEPENDENCY_POLICY_REASON_ID,
    DEPENDENCY_POLICY_SAVE_ID, DEPENDENCY_POLICY_WAIVER_REASON_ID, dependency_policy_days_id,
    dependency_policy_kind_id, dependency_policy_scope_id,
};
use crate::model::{
    DependencyAction, POLICY_DURATIONS, POLICY_KINDS, POLICY_SCOPES, PolicyField, PolicyFormView,
};
use crate::molecules::{Segment, segmented_control};
use crate::theme;

pub(super) fn kind_label(kind: PolicyKind) -> &'static str {
    match kind {
        PolicyKind::Defer => copy::DEPENDENCY_POLICY_KIND_DEFER,
        PolicyKind::Skip => copy::DEPENDENCY_POLICY_KIND_SKIP,
        PolicyKind::Stay | PolicyKind::Waiver => copy::DEPENDENCY_POLICY_KIND_STAY,
    }
}

fn scope_label(scope: PolicyScope) -> &'static str {
    match scope {
        PolicyScope::Repository => copy::DEPENDENCY_POLICY_SCOPE_REPOSITORY,
        PolicyScope::Manifest => copy::DEPENDENCY_POLICY_SCOPE_MANIFEST,
    }
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap_1().child(caps_title(label)).child(control)
}

fn reason_input(
    id: &'static str,
    text: &str,
    placeholder: &'static str,
    target: PolicyField,
    form: &PolicyFormView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    text_input(
        id,
        text,
        placeholder,
        form.field == target,
        theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX,
    )
    .on_click(action_click(on_action, DependencyAction::FocusPolicyField(target)))
}

fn waiver_fieldset(form: &PolicyFormView, on_action: &ActionHandler<DependencyAction>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(caps_title(copy::DEPENDENCY_POLICY_WAIVER_TITLE))
        .children(form.advisories.iter().map(|id| meta_text(SharedString::from(id.clone()))))
        .child(reason_input(
            DEPENDENCY_POLICY_WAIVER_REASON_ID,
            &form.waiver_reason,
            copy::DEPENDENCY_POLICY_WAIVER_REASON_PLACEHOLDER,
            PolicyField::WaiverReason,
            form,
            on_action,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(toggle(
                    DEPENDENCY_POLICY_ACK_ID,
                    form.accepted,
                    true,
                    action_click(on_action, DependencyAction::TogglePolicyAcknowledged),
                ))
                .child(muted_text(copy::DEPENDENCY_POLICY_WAIVER_ACK)),
        )
}

pub fn dependency_policy_form(
    form: &PolicyFormView,
    host: Stateful<Div>,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let kinds: Vec<Segment<DependencyAction>> = POLICY_KINDS
        .iter()
        .enumerate()
        .map(|(index, kind)| Segment {
            id: dependency_policy_kind_id(index),
            label: kind_label(*kind).into(),
            selected: form.kind == *kind,
            enabled: true,
            action: DependencyAction::OpenPolicyForm(*kind),
        })
        .collect();
    let scopes: Vec<Segment<DependencyAction>> = POLICY_SCOPES
        .iter()
        .enumerate()
        .map(|(index, scope)| Segment {
            id: dependency_policy_scope_id(index),
            label: scope_label(*scope).into(),
            selected: form.scope == *scope,
            enabled: true,
            action: DependencyAction::SetPolicyScope(*scope),
        })
        .collect();
    let durations: Vec<Segment<DependencyAction>> = POLICY_DURATIONS
        .iter()
        .map(|days| Segment {
            id: dependency_policy_days_id(*days),
            label: copy::dependency_policy_duration(*days).into(),
            selected: form.days == *days,
            enabled: true,
            action: DependencyAction::SetPolicyDays(*days),
        })
        .collect();
    host.flex()
        .flex_col()
        .gap_2()
        .child(segmented_control(kinds, on_action))
        .child(field(
            copy::DEPENDENCY_POLICY_REASON_LABEL,
            reason_input(
                DEPENDENCY_POLICY_REASON_ID,
                &form.reason,
                copy::DEPENDENCY_POLICY_REASON_PLACEHOLDER,
                PolicyField::Reason,
                form,
                on_action,
            ),
        ))
        .child(field(copy::DEPENDENCY_POLICY_SCOPE_LABEL, segmented_control(scopes, on_action)))
        .children(form.until.as_ref().map(|until| {
            field(
                copy::DEPENDENCY_POLICY_DURATION_LABEL,
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(segmented_control(durations, on_action))
                    .child(meta_text(SharedString::from(until.clone()))),
            )
        }))
        .children((!form.advisories.is_empty()).then(|| waiver_fieldset(form, on_action)))
        .child(meta_text(copy::DEPENDENCY_POLICY_HINT))
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(button(
                    ButtonKind::Ghost,
                    DEPENDENCY_POLICY_CANCEL_ID,
                    copy::DEPENDENCY_POLICY_CANCEL,
                    true,
                    action_click(on_action, DependencyAction::CancelPolicyForm),
                ))
                .child(button(
                    ButtonKind::Primary,
                    DEPENDENCY_POLICY_SAVE_ID,
                    copy::DEPENDENCY_POLICY_SAVE,
                    form.ready,
                    action_click(on_action, DependencyAction::SavePolicy),
                )),
        )
}
