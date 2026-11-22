use gpui::prelude::*;
use gpui::{App, Div, SharedString, Stateful, div, rgb};
use shared_types::{PolicyKind, PolicyScope, WAIVER_MAX_DAYS};

use crate::atoms::{
    ActionHandler, ButtonKind, FocusRing, action_click, button, caps_title, meta_text, muted_text,
    stepper, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_POLICY_ACK_ID, DEPENDENCY_POLICY_CANCEL_ID, DEPENDENCY_POLICY_DAYS_STEPPER_ID,
    DEPENDENCY_POLICY_REASON_ID, DEPENDENCY_POLICY_SAVE_ID, DEPENDENCY_POLICY_WAIVER_REASON_ID,
    dependency_policy_days_id, dependency_policy_kind_id, dependency_policy_scope_id,
};
use crate::model::{
    DependencyAction, POLICY_DAYS_STEP, POLICY_DURATIONS, POLICY_KINDS, POLICY_MIN_DAYS,
    POLICY_SCOPES, PolicyField, PolicyFormView,
};
use crate::molecules::{Segment, focus_segment, segmented_control};
use crate::theme;

pub type PolicyFocus<'a> = (&'a FocusRing, &'a App);

pub struct PolicyHost<'a> {
    pub element: Stateful<Div>,
    pub focused: bool,
    pub focus: PolicyFocus<'a>,
}

fn scope_label(scope: PolicyScope) -> &'static str {
    match scope {
        PolicyScope::Repository => copy::DEPENDENCY_POLICY_SCOPE_REPOSITORY,
        PolicyScope::Manifest => copy::DEPENDENCY_POLICY_SCOPE_MANIFEST,
    }
}

pub(super) fn kind_segments(
    selected: Option<PolicyKind>,
    stay_enabled: bool,
    focus: PolicyFocus<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Vec<Segment> {
    POLICY_KINDS
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let enabled = *kind != PolicyKind::Stay || stay_enabled;
            focus_segment(
                focus,
                dependency_policy_kind_id(index),
                copy::dependency_policy_kind_label(*kind),
                (selected == Some(*kind), enabled),
                action_click(on_action, DependencyAction::OpenPolicyForm(*kind)),
            )
        })
        .collect()
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap_1().child(caps_title(label)).child(control)
}

fn reason_input(
    id: &'static str,
    text: &str,
    placeholder: &'static str,
    (target, active): (PolicyField, bool),
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    text_input(id, text, placeholder, active, theme::POLICY_REASON_MIN_HEIGHT_PX)
        .on_click(action_click(on_action, DependencyAction::FocusPolicyField(target)))
}

fn waiver_fieldset(
    form: &PolicyFormView,
    (active, (ring, app)): (bool, PolicyFocus<'_>),
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(caps_title(copy::DEPENDENCY_POLICY_WAIVER_TITLE))
        .children(form.advisories.first().map(|first| {
            meta_text(SharedString::from(copy::dependency_policy_advisory_summary(
                first,
                form.advisories.len() - 1,
            )))
        }))
        .child(reason_input(
            DEPENDENCY_POLICY_WAIVER_REASON_ID,
            &form.draft.waiver_reason,
            copy::DEPENDENCY_POLICY_WAIVER_REASON_PLACEHOLDER,
            (PolicyField::WaiverReason, active),
            on_action,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ring.wrap(
                    toggle(
                        DEPENDENCY_POLICY_ACK_ID,
                        form.draft.accepted,
                        true,
                        action_click(on_action, DependencyAction::TogglePolicyAcknowledged),
                    ),
                    &SharedString::from(DEPENDENCY_POLICY_ACK_ID),
                    app,
                ))
                .child(muted_text(copy::DEPENDENCY_POLICY_WAIVER_ACK)),
        )
        .child(meta_text(copy::DEPENDENCY_POLICY_WAIVER_CAP_NOTE))
}

fn duration_field(
    form: &PolicyFormView,
    focus: PolicyFocus<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let capped = !form.advisories.is_empty();
    let durations = POLICY_DURATIONS
        .iter()
        .map(|days| {
            focus_segment(
                focus,
                dependency_policy_days_id(*days),
                copy::dependency_policy_duration(*days),
                (form.draft.days == *days, !capped || *days <= WAIVER_MAX_DAYS),
                action_click(on_action, DependencyAction::SetPolicyDays(*days)),
            )
        })
        .collect();
    let days = form.draft.days;
    let until = div()
        .children(form.until.as_ref().map(|until| meta_text(SharedString::from(until.clone()))));
    field(
        copy::DEPENDENCY_POLICY_DURATION_LABEL,
        div().flex().flex_col().gap_1().child(segmented_control(durations)).child(stepper(
            DEPENDENCY_POLICY_DAYS_STEPPER_ID,
            until,
            (days > POLICY_MIN_DAYS, days < form.max_days),
            Some(focus),
            action_click(on_action, DependencyAction::SetPolicyDays(days - POLICY_DAYS_STEP)),
            action_click(on_action, DependencyAction::SetPolicyDays(days + POLICY_DAYS_STEP)),
        )),
    )
}

pub fn dependency_policy_form(
    form: &PolicyFormView,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let draft = &form.draft;
    let focus = host.focus;
    let (ring, app) = focus;
    let active = |target| host.focused && draft.field == target;
    let scopes = POLICY_SCOPES
        .iter()
        .enumerate()
        .map(|(index, scope)| {
            focus_segment(
                focus,
                dependency_policy_scope_id(index),
                scope_label(*scope),
                (draft.scope == *scope, true),
                action_click(on_action, DependencyAction::SetPolicyScope(*scope)),
            )
        })
        .collect();
    host.element
        .flex()
        .flex_col()
        .gap_2()
        .child(segmented_control(kind_segments(
            Some(draft.kind),
            form.stay_enabled,
            focus,
            on_action,
        )))
        .child(field(
            copy::DEPENDENCY_POLICY_REASON_LABEL,
            reason_input(
                DEPENDENCY_POLICY_REASON_ID,
                &draft.reason,
                copy::DEPENDENCY_POLICY_REASON_PLACEHOLDER,
                (PolicyField::Reason, active(PolicyField::Reason)),
                on_action,
            ),
        ))
        .child(field(copy::DEPENDENCY_POLICY_SCOPE_LABEL, segmented_control(scopes)))
        .children(form.shows_days.then(|| duration_field(form, focus, on_action)))
        .children(
            (!form.advisories.is_empty()).then(|| {
                waiver_fieldset(form, (active(PolicyField::WaiverReason), focus), on_action)
            }),
        )
        .child(meta_text(SharedString::from(form.hint.clone())))
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(ring.wrap(
                    button(
                        ButtonKind::Ghost,
                        DEPENDENCY_POLICY_CANCEL_ID,
                        copy::DEPENDENCY_POLICY_CANCEL,
                        true,
                        action_click(on_action, DependencyAction::CancelPolicyForm),
                    ),
                    &SharedString::from(DEPENDENCY_POLICY_CANCEL_ID),
                    app,
                ))
                .child(ring.wrap(
                    button(
                        ButtonKind::Primary,
                        DEPENDENCY_POLICY_SAVE_ID,
                        copy::DEPENDENCY_POLICY_SAVE,
                        form.ready,
                        action_click(on_action, DependencyAction::SavePolicy),
                    ),
                    &SharedString::from(DEPENDENCY_POLICY_SAVE_ID),
                    app,
                )),
        )
}
