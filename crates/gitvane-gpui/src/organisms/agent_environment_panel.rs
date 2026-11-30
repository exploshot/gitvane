use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, deferred, div};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, action_click, badge, button, muted_text,
    section_title,
};
use crate::copy;
use crate::element_ids::{
    AGENT_ENV_APPROVAL, AGENT_ENV_APPROVE_ID, AGENT_ENV_PANEL_SELECTOR, AGENT_ENV_PRUNE_ID,
    AGENT_ENV_REBUILD_ID, AGENT_ENV_REFRESH_ID,
};
use crate::model::{
    AgentEnvironmentModel, ConsequenceView, EnvironmentAction, EnvironmentReady, EnvironmentView,
    ManagementConfirmation,
};
use crate::molecules::{centred_empty_state, inspector_field_row, inspector_mono_field_row};
use crate::organisms::{consequence_confirmation, modal_frame};
use crate::theme;
use gpui_base::v_flex;

type Handler = ActionHandler<EnvironmentAction>;

fn toolbar(model: &AgentEnvironmentModel, on_action: &Handler) -> Div {
    let enabled = !model.busy();
    let buttons = [
        (
            ButtonKind::Secondary,
            AGENT_ENV_REFRESH_ID,
            copy::REFRESH,
            enabled,
            EnvironmentAction::Refresh,
        ),
        (
            ButtonKind::Secondary,
            AGENT_ENV_REBUILD_ID,
            copy::AGENT_ENV_REBUILD,
            enabled && model.configured(),
            EnvironmentAction::Rebuild,
        ),
        (
            ButtonKind::Danger,
            AGENT_ENV_PRUNE_ID,
            copy::AGENT_ENV_PRUNE,
            enabled,
            EnvironmentAction::Prune,
        ),
    ];
    div().flex().gap_2().children(buttons.map(|(kind, id, label, enabled, action)| {
        button(kind, id, label, enabled, action_click(on_action, action))
    }))
}

fn hosts(model: &AgentEnvironmentModel, ready: &EnvironmentReady, on_action: &Handler) -> Div {
    let rows: Vec<Div> = ready
        .hosts
        .iter()
        .map(|(label, host)| inspector_mono_field_row(label, SharedString::from(host.clone())))
        .collect();
    let (label, tone) = if ready.approved {
        (copy::AGENT_ENV_APPROVED, BadgeTone::Success)
    } else {
        (copy::AGENT_ENV_NOT_APPROVED, BadgeTone::Warning)
    };
    v_flex()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(section_title(copy::AGENT_ENV_HOSTS_TITLE))
                .child(badge(label, tone))
                .children(ready.approvable.then(|| {
                    button(
                        ButtonKind::Primary,
                        AGENT_ENV_APPROVE_ID,
                        copy::CONSENT_APPROVE,
                        !model.busy(),
                        action_click(on_action, EnvironmentAction::RequestApproval),
                    )
                })),
        )
        .children(rows.is_empty().then(|| muted_text(copy::AGENT_ENV_NO_HOSTS)))
        .children(rows)
}

fn ready_body(model: &AgentEnvironmentModel, ready: &EnvironmentReady, on_action: &Handler) -> Div {
    v_flex()
        .gap_2()
        .children(ready.facts.iter().map(|&(label, ref value)| {
            inspector_field_row(label, SharedString::from(value.clone()), None)
        }))
        .child(hosts(model, ready, on_action))
}

fn state(icon: IconName, title: &'static str, detail: &'static str) -> Div {
    centred_empty_state(icon, title, detail, AGENT_ENV_PANEL_SELECTOR)
}

pub fn agent_environment_panel(model: &AgentEnvironmentModel, on_action: &Handler) -> AnyElement {
    let body = match model.environment_view() {
        EnvironmentView::Waiting => div(),
        EnvironmentView::NotConfigured => state(
            IconName::Info,
            copy::AGENT_ENV_NOT_CONFIGURED_TITLE,
            copy::AGENT_ENV_NOT_CONFIGURED,
        ),
        EnvironmentView::Ready(ready) => ready_body(model, &ready, on_action),
    };
    v_flex()
        .debug_selector(|| AGENT_ENV_PANEL_SELECTOR.to_owned())
        .gap(gpui::px(theme::AGENT_INSPECTOR_GAP_PX))
        .child(toolbar(model, on_action))
        .child(body)
        .into_any_element()
}

pub fn agent_environment_confirmation(
    model: &AgentEnvironmentModel,
    on_action: &Handler,
) -> Option<AnyElement> {
    let (digest, lines) = model.pending_approval()?;
    let text = ManagementConfirmation {
        title: copy::AGENT_ENV_APPROVE_TITLE,
        warning: copy::AGENT_ENV_APPROVE_WARNING,
        confirm: copy::CONSENT_APPROVE,
        subject: digest,
    };
    let consequence = ConsequenceView {
        lines: lines.into_iter().map(SharedString::from).collect(),
        blockers: Vec::new(),
        confirmable: true,
    };
    let dialog = consequence_confirmation(
        AGENT_ENV_APPROVAL,
        &text,
        &consequence,
        Box::new(action_click(on_action, EnvironmentAction::ConfirmApproval)),
        Box::new(action_click(on_action, EnvironmentAction::DismissApproval)),
    );
    Some(
        deferred(modal_frame(dialog).bg(theme::MODAL_SCRIM.rgba()))
            .with_priority(1)
            .into_any_element(),
    )
}
