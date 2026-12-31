use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;
use texts::Caption;

use gpui::{App, Div, SharedString, Stateful, Window, rgb};
use shared_types::{PolicyKind, PolicyScope, WAIVER_MAX_DAYS};

use crate::atoms::{
    ActionHandler, ButtonKind, FocusWire, TextInput, action_press, action_press_if, button,
    caps_title, dialog_actions, meta_text, muted_text, steady_hint, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_POLICY_ACK_ID, DEPENDENCY_POLICY_CANCEL_ID, DEPENDENCY_POLICY_DATE_ID,
    DEPENDENCY_POLICY_REASON_ID, DEPENDENCY_POLICY_SAVE_ID, DEPENDENCY_POLICY_WAIVER_REASON_ID,
    dependency_policy_days_id, dependency_policy_kind_id, dependency_policy_scope_id,
};
use crate::model::{
    DependencyAction, POLICY_DURATIONS, POLICY_KINDS, POLICY_SCOPES, PolicyField, PolicyFormView,
};
use crate::molecules::{Segment, focus_segment, outlined_card, segmented_control};
use crate::theme;

pub struct PolicyHost<'a> {
    pub element: Stateful<Div>,
    pub focus: FocusWire<'a>,
    pub typed: PolicyTyped,
}

pub type PolicyTyped = Rc<dyn Fn(PolicyField, String, &mut Window, &mut App)>;

fn scope_label(scope: PolicyScope) -> ::texts::Text {
    match scope {
        PolicyScope::Repository => copy::DEPENDENCY_POLICY_SCOPE_REPOSITORY,
        PolicyScope::Manifest => copy::DEPENDENCY_POLICY_SCOPE_MANIFEST,
    }
}

pub(super) fn kind_segments(
    selected: Option<PolicyKind>,
    stay_enabled: bool,
    kinds: &[(PolicyKind, String)],
    focus: FocusWire<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Vec<Segment> {
    kinds
        .iter()
        .enumerate()
        .map(|(index, (kind, label))| {
            let enabled = *kind != PolicyKind::Stay || stay_enabled;
            focus_segment(
                focus,
                dependency_policy_kind_id(index),
                label.clone(),
                selected == Some(*kind),
                action_press_if(enabled, on_action, DependencyAction::OpenPolicyForm(*kind)),
            )
        })
        .collect()
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    layout::column(layout::COMPACT).child(caps_title(label)).child(control)
}

fn policy_input(
    id: &'static str,
    text: &str,
    placeholder: impl Into<Caption>,
    target: PolicyField,
    typed: &PolicyTyped,
) -> TextInput {
    let placeholder: Caption = placeholder.into();
    let typed = typed.clone();
    text_input(id, text, placeholder, move |text, window, cx| typed(target, text, window, cx))
}

fn waiver_fieldset(
    form: &PolicyFormView,
    ((ring, app), typed): (FocusWire<'_>, &PolicyTyped),
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    outlined_card()
        .gap(layout::COMPACT)
        .p_2()
        .child(caps_title(copy::DEPENDENCY_POLICY_WAIVER_TITLE))
        .children(form.advisories.first().map(|first| {
            meta_text(SharedString::from(copy::dependency_policy_advisory_summary(
                first,
                form.advisories.len() - 1,
            )))
        }))
        .children((form.draft.kind != PolicyKind::Waiver).then(|| {
            policy_input(
                DEPENDENCY_POLICY_WAIVER_REASON_ID,
                &form.draft.waiver_reason,
                copy::DEPENDENCY_POLICY_WAIVER_REASON_PLACEHOLDER,
                PolicyField::WaiverReason,
                typed,
            )
            .multiline(theme::POLICY_REASON_MIN_HEIGHT_PX)
        }))
        .child(
            layout::inline(layout::NORMAL)
                .child(ring.wrap_static(
                    toggle(
                        DEPENDENCY_POLICY_ACK_ID,
                        form.draft.accepted,
                        action_press(on_action, DependencyAction::TogglePolicyAcknowledged),
                    ),
                    DEPENDENCY_POLICY_ACK_ID,
                    app,
                ))
                .child(muted_text(copy::DEPENDENCY_POLICY_WAIVER_ACK)),
        )
        .child(meta_text(copy::DEPENDENCY_POLICY_WAIVER_CAP_NOTE))
}

fn duration_field(
    form: &PolicyFormView,
    (focus, typed): (FocusWire<'_>, &PolicyTyped),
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
                form.draft.date.is_empty() && form.draft.days == *days,
                action_press_if(
                    !capped || *days <= WAIVER_MAX_DAYS,
                    on_action,
                    DependencyAction::SetPolicyDays(*days),
                ),
            )
        })
        .collect();
    let date = policy_input(
        DEPENDENCY_POLICY_DATE_ID,
        &form.draft.date,
        copy::DEPENDENCY_POLICY_DATE_PLACEHOLDER,
        PolicyField::Date,
        typed,
    )
    .invalid(form.date_invalid);
    let until = steady_hint(SharedString::from(form.until.iter().cloned().collect::<String>()))
        .when(form.date_invalid, |line| line.text_color(rgb(theme::palette().danger)));
    field(
        copy::DEPENDENCY_POLICY_DURATION_LABEL.as_str(),
        layout::column(layout::COMPACT)
            .child(segmented_control(durations))
            .child(date)
            .child(until),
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
    let typed = host.typed;
    let scopes = POLICY_SCOPES
        .iter()
        .enumerate()
        .map(|(index, scope)| {
            focus_segment(
                focus,
                dependency_policy_scope_id(index),
                scope_label(*scope),
                draft.scope == *scope,
                action_press(on_action, DependencyAction::SetPolicyScope(*scope)),
            )
        })
        .collect();
    let why = match draft.kind {
        PolicyKind::Waiver => copy::DEPENDENCY_POLICY_ACCEPT_REASON_PLACEHOLDER,
        _ => copy::DEPENDENCY_POLICY_REASON_PLACEHOLDER,
    };
    host.element
        .flex()
        .flex_col()
        .gap_2()
        .children((draft.kind != PolicyKind::Waiver).then(|| {
            let kinds = POLICY_KINDS
                .map(|kind| (kind, copy::dependency_policy_kind_label(kind).to_owned()));
            segmented_control(kind_segments(
                Some(draft.kind),
                form.stay_enabled,
                &kinds,
                focus,
                on_action,
            ))
        }))
        .child(field(
            copy::DEPENDENCY_POLICY_REASON_LABEL.as_str(),
            policy_input(
                DEPENDENCY_POLICY_REASON_ID,
                &draft.reason,
                why,
                PolicyField::Reason,
                &typed,
            )
            .multiline(theme::POLICY_REASON_MIN_HEIGHT_PX)
            .autofocus(true),
        ))
        .child(field(copy::DEPENDENCY_POLICY_SCOPE_LABEL.as_str(), segmented_control(scopes)))
        .children(form.shows_days.then(|| duration_field(form, (focus, &typed), on_action)))
        .children(
            (!form.advisories.is_empty())
                .then(|| waiver_fieldset(form, (focus, &typed), on_action)),
        )
        .child(steady_hint(SharedString::from(form.hint.clone())))
        .child(dialog_actions(
            ring.wrap_static(
                button(
                    ButtonKind::Ghost,
                    DEPENDENCY_POLICY_CANCEL_ID,
                    copy::CANCEL.as_str(),
                    action_press(on_action, DependencyAction::CancelPolicyForm),
                ),
                DEPENDENCY_POLICY_CANCEL_ID,
                app,
            ),
            ring.wrap_static(
                button(
                    ButtonKind::Primary,
                    DEPENDENCY_POLICY_SAVE_ID,
                    copy::DEPENDENCY_POLICY_SAVE,
                    action_press_if(form.ready, on_action, DependencyAction::SavePolicy),
                ),
                DEPENDENCY_POLICY_SAVE_ID,
                app,
            ),
        ))
}
