use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use crate::atoms::{ActionHandler, BadgeTone, ButtonKind, IconName, action_click, badge, button};
use crate::copy;
use crate::element_ids::{
    AGENT_ENV_APPROVAL, AGENT_ENV_APPROVE_ID, AGENT_ENV_PANEL_SELECTOR, AGENT_ENV_PRUNE_ID,
    AGENT_ENV_REBUILD_ID, AGENT_ENV_REFRESH_ID,
};
use crate::model::{AgentEnvironmentModel, EnvironmentAction as Action, EnvironmentView};
use crate::molecules::{
    centred_empty_state, inspector_field_row, inspector_mono_field_row, titled_section,
};
use crate::organisms::{consequence_confirmation, scrim_modal};
use crate::theme;
use gpui_base::v_flex;

type Handler = ActionHandler<Action>;

fn toolbar(model: &AgentEnvironmentModel, on_action: &Handler) -> Div {
    let buttons = [
        (ButtonKind::Secondary, AGENT_ENV_REFRESH_ID, copy::REFRESH, Action::Refresh),
        (ButtonKind::Secondary, AGENT_ENV_REBUILD_ID, copy::AGENT_ENV_REBUILD, Action::Rebuild),
        (ButtonKind::Danger, AGENT_ENV_PRUNE_ID, copy::AGENT_ENV_PRUNE, Action::Prune),
    ];
    div().flex().gap_2().children(buttons.map(|(kind, id, label, action)| {
        button(kind, id, label, model.enabled(action), action_click(on_action, action))
    }))
}

fn badges(model: &AgentEnvironmentModel, approved: bool, on_action: &Handler) -> Vec<AnyElement> {
    let tone = if approved { BadgeTone::Success } else { BadgeTone::Warning };
    let approve = model.approval_digest().map(|_| {
        let enabled = model.enabled(Action::RequestApproval);
        let click = action_click(on_action, Action::RequestApproval);
        button(ButtonKind::Primary, AGENT_ENV_APPROVE_ID, copy::CONSENT_APPROVE, enabled, click)
            .into_any_element()
    });
    let state = badge(copy::agent_env_approval(approved), tone).into_any_element();
    [state].into_iter().chain(approve).collect()
}

pub fn agent_environment_panel(model: &AgentEnvironmentModel, on_action: &Handler) -> AnyElement {
    let body = match model.environment_view() {
        EnvironmentView::Waiting => div(),
        EnvironmentView::NotConfigured => centred_empty_state(
            IconName::Info,
            copy::AGENT_ENV_NOT_CONFIGURED_TITLE,
            copy::AGENT_ENV_NOT_CONFIGURED,
            AGENT_ENV_PANEL_SELECTOR,
        ),
        EnvironmentView::Ready { facts, hosts, approved } => v_flex()
            .gap_2()
            .children(
                facts.into_iter().map(|(label, value)| inspector_field_row(label, value, None)),
            )
            .child(titled_section(
                copy::AGENT_ENV_HOSTS_TITLE,
                badges(model, approved, on_action),
                hosts.into_iter().map(|(label, host)| inspector_mono_field_row(label, host)),
                copy::AGENT_ENV_NO_HOSTS,
            )),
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
    let (text, consequence) = model.pending_approval()?;
    Some(scrim_modal(consequence_confirmation(
        AGENT_ENV_APPROVAL,
        &text,
        &consequence,
        Box::new(action_click(on_action, Action::ConfirmApproval)),
        Box::new(action_click(on_action, Action::DismissApproval)),
    )))
}
