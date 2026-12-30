use crate::organisms::modal_around;
use gpui::prelude::*;
use gpui::{AnyElement, Div};

use crate::atoms::{ActionHandler, BadgeTone, ButtonKind, action_click, badge, button, press_if};
use crate::copy;
use crate::element_ids::{
    AGENT_ENV_APPROVAL, AGENT_ENV_APPROVE_ID, AGENT_ENV_CACHE_ID, AGENT_ENV_HOSTS_ID,
    AGENT_ENV_PANEL_SELECTOR, AGENT_ENV_PRUNE_ID, AGENT_ENV_REBUILD_ID, AGENT_ENV_REFRESH_ID,
    AGENT_ENV_SNAPSHOT_ID,
};
use crate::messages::escape_control;
use crate::model::{AgentEnvironmentModel, EnvironmentAction as Action, host_rows};
use crate::molecules::{inspector_field_row, inspector_mono_field_row, label_actions_row};
use crate::organisms::consequence_confirmation;
use gpui_base::v_flex;

type Handler = ActionHandler<Action>;

fn action_button(
    model: &AgentEnvironmentModel,
    (kind, id, label): (ButtonKind, &'static str, &'static str),
    action: Action,
    on_action: &Handler,
) -> AnyElement {
    let click = press_if(model.enabled(action), action_click(on_action, action));
    button(kind, id, label, click).into_any_element()
}

fn snapshot_row(model: &AgentEnvironmentModel, on_action: &Handler) -> Div {
    let (state, tone) = match model.environment.ready() {
        None => (copy::AGENT_SETUP_STEP_UNKNOWN, BadgeTone::Neutral),
        Some((status, _)) if !status.configured => {
            (copy::AGENT_ENV_NOT_CONFIGURED_TITLE, BadgeTone::Neutral)
        }
        Some((status, _)) if status.cached => (copy::AGENT_ENV_CACHED, BadgeTone::Success),
        Some(_) => (copy::AGENT_ENV_NOT_CACHED, BadgeTone::Warning),
    };
    let refresh = (ButtonKind::Secondary, AGENT_ENV_REFRESH_ID, copy::REFRESH);
    let rebuild = (ButtonKind::Secondary, AGENT_ENV_REBUILD_ID, copy::AGENT_ENV_REBUILD);
    let controls = [
        badge(state, tone).into_any_element(),
        action_button(model, refresh, Action::Refresh, on_action),
        action_button(model, rebuild, Action::Rebuild, on_action),
    ];
    label_actions_row(
        AGENT_ENV_SNAPSHOT_ID.into(),
        copy::AGENT_ENV_FACT_SNAPSHOT,
        &copy::ABOUT_ROW_AGENT_SNAPSHOT,
        controls,
    )
}

fn hosts_controls(
    model: &AgentEnvironmentModel,
    approved: bool,
    requested: bool,
    on_action: &Handler,
) -> Vec<AnyElement> {
    let (state, tone) = match (requested, approved) {
        (false, _) => (copy::AGENT_ENV_NO_HOSTS, BadgeTone::Neutral),
        (true, true) => (copy::agent_env_approval(true), BadgeTone::Success),
        (true, false) => (copy::agent_env_approval(false), BadgeTone::Warning),
    };
    let approve = model.approval_digest().map(|_| {
        let button = (ButtonKind::Primary, AGENT_ENV_APPROVE_ID, copy::CONSENT_APPROVE);
        action_button(model, button, Action::RequestApproval, on_action)
    });
    [badge(state, tone).into_any_element()].into_iter().chain(approve).collect()
}

pub fn agent_environment_panel(model: &AgentEnvironmentModel, on_action: &Handler) -> AnyElement {
    let body = model.environment.ready().map(|(status, approval)| {
        let prune = (ButtonKind::Danger, AGENT_ENV_PRUNE_ID, copy::AGENT_ENV_PRUNE);
        let cache = label_actions_row(
            AGENT_ENV_CACHE_ID.into(),
            copy::AGENT_ENV_CACHE,
            &copy::ABOUT_ROW_AGENT_CACHE,
            [
                badge(copy::consent_bytes(status.cache.bytes), BadgeTone::Neutral)
                    .into_any_element(),
                action_button(model, prune, Action::Prune, on_action),
            ],
        );
        let hosts = host_rows(approval);
        let approval_row = label_actions_row(
            AGENT_ENV_HOSTS_ID.into(),
            copy::AGENT_ENV_HOSTS_TITLE,
            &copy::ABOUT_ROW_AGENT_HOSTS,
            hosts_controls(model, approval.approved, !hosts.is_empty(), on_action),
        );
        let mut facts = vec![
            (copy::AGENT_ENV_FACT_ENTRIES, status.cache.entries.to_string()),
            (copy::AGENT_ENV_FACT_BUDGET, copy::consent_bytes(status.cache.budget_bytes)),
        ];
        if let Some(key) = &status.snapshot_key {
            facts.insert(0, (copy::AGENT_ENV_FACT_KEY, escape_control(key)));
        }
        if let Some(digest) = &approval.host_set_digest {
            facts.push((copy::AGENT_ENV_FACT_DIGEST, escape_control(digest)));
        }
        v_flex()
            .gap_2()
            .child(cache)
            .children(
                facts.into_iter().map(|(label, value)| inspector_field_row(label, value, None)),
            )
            .child(approval_row)
            .children(hosts.into_iter().map(|(label, host)| inspector_mono_field_row(label, host)))
    });
    v_flex()
        .debug_selector(|| AGENT_ENV_PANEL_SELECTOR.to_owned())
        .child(snapshot_row(model, on_action))
        .children(body)
        .into_any_element()
}

pub fn agent_environment_confirmation(
    model: &AgentEnvironmentModel,
    on_action: &Handler,
) -> Option<AnyElement> {
    let (text, consequence) = model.pending_approval()?;
    Some(
        modal_around(consequence_confirmation(
            AGENT_ENV_APPROVAL,
            &text,
            &consequence,
            true,
            Box::new(action_click(on_action, Action::ConfirmApproval)),
            Box::new(action_click(on_action, Action::DismissApproval)),
        ))
        .show(),
    )
}
