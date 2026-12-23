use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, action_click, badge, button, press_if,
};
use crate::copy;
use crate::element_ids::{
    AGENT_ENV_APPROVAL, AGENT_ENV_APPROVE_ID, AGENT_ENV_PANEL_SELECTOR, AGENT_ENV_PRUNE_ID,
    AGENT_ENV_REBUILD_ID, AGENT_ENV_REFRESH_ID,
};
use crate::messages::escape_control;
use crate::model::{AgentEnvironmentModel, EnvironmentAction as Action, host_rows};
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
        button(kind, id, label, press_if(model.enabled(action), action_click(on_action, action)))
    }))
}

fn badges(model: &AgentEnvironmentModel, approved: bool, on_action: &Handler) -> Vec<AnyElement> {
    let tone = if approved { BadgeTone::Success } else { BadgeTone::Warning };
    let approve = model.approval_digest().map(|_| {
        let enabled = model.enabled(Action::RequestApproval);
        let click = action_click(on_action, Action::RequestApproval);
        button(
            ButtonKind::Primary,
            AGENT_ENV_APPROVE_ID,
            copy::CONSENT_APPROVE,
            press_if(enabled, click),
        )
        .into_any_element()
    });
    let state = badge(copy::agent_env_approval(approved), tone).into_any_element();
    [state].into_iter().chain(approve).collect()
}

pub fn agent_environment_panel(model: &AgentEnvironmentModel, on_action: &Handler) -> AnyElement {
    let body = match model.environment.ready() {
        None => div(),
        Some((status, _)) if !status.configured => centred_empty_state(
            IconName::Info,
            copy::AGENT_ENV_NOT_CONFIGURED_TITLE,
            copy::AGENT_ENV_NOT_CONFIGURED,
            AGENT_ENV_PANEL_SELECTOR,
        ),
        Some((status, approval)) => {
            let mut facts = vec![
                (copy::AGENT_ENV_FACT_CACHED, copy::agent_env_yes_no(status.cached).to_owned()),
                (copy::AGENT_ENV_FACT_ENTRIES, status.cache.entries.to_string()),
                (copy::AGENT_ENV_FACT_SIZE, copy::consent_bytes(status.cache.bytes)),
                (copy::AGENT_ENV_FACT_BUDGET, copy::consent_bytes(status.cache.budget_bytes)),
            ];
            if let Some(key) = &status.snapshot_key {
                facts.insert(0, (copy::AGENT_ENV_FACT_SNAPSHOT, escape_control(key)));
            }
            if let Some(digest) = &approval.host_set_digest {
                facts.push((copy::AGENT_ENV_FACT_DIGEST, escape_control(digest)));
            }
            v_flex()
                .gap_2()
                .children(
                    facts.into_iter().map(|(label, value)| inspector_field_row(label, value, None)),
                )
                .child(titled_section(
                    copy::AGENT_ENV_HOSTS_TITLE,
                    badges(model, approval.approved, on_action),
                    host_rows(approval)
                        .into_iter()
                        .map(|(label, host)| inspector_mono_field_row(label, host)),
                    copy::AGENT_ENV_NO_HOSTS,
                ))
        }
    };
    v_flex()
        .debug_selector(|| AGENT_ENV_PANEL_SELECTOR.to_owned())
        .gap(gpui::px(theme::SPACE_16_PX))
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
        false,
        Box::new(action_click(on_action, Action::ConfirmApproval)),
        Box::new(action_click(on_action, Action::DismissApproval)),
    )))
}
