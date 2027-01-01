use crate::organisms::modal_around;
use gpui::prelude::*;
use gpui::{AnyElement, Div};

use crate::atoms::{ActionHandler, BadgeTone, ButtonKind, action_click, badge, button, press_if};
use crate::copy;
use crate::element_ids::{
    AGENT_ENV_APPROVAL, AGENT_ENV_APPROVE_ID, AGENT_ENV_CACHE_ID, AGENT_ENV_HOSTS_ID,
    AGENT_ENV_PRUNE_ID, AGENT_ENV_REBUILD_ID, AGENT_ENV_REFRESH_ID, AGENT_ENV_SNAPSHOT_ID,
};
use crate::messages::escape_control;
use crate::model::{AgentEnvironmentModel, EnvironmentAction as Action, approval_rows};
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
        None => (copy::COMMON_NOT_CHECKED.as_str(), BadgeTone::Neutral),
        Some((status, _)) if !status.configured => {
            (copy::AGENT_ENV_NOT_CONFIGURED_TITLE.as_str(), BadgeTone::Neutral)
        }
        Some((status, _)) if status.cached => (copy::AGENT_ENV_CACHED.as_str(), BadgeTone::Success),
        Some(_) => (copy::AGENT_ENV_NOT_CACHED.as_str(), BadgeTone::Warning),
    };
    let refresh = (ButtonKind::Secondary, AGENT_ENV_REFRESH_ID, copy::COMMON_REFRESH.as_str());
    let rebuild = (ButtonKind::Secondary, AGENT_ENV_REBUILD_ID, copy::AGENT_ENV_REBUILD.as_str());
    let controls = [
        badge(state, tone).into_any_element(),
        action_button(model, refresh, Action::Refresh, on_action),
        action_button(model, rebuild, Action::Rebuild, on_action),
    ];
    label_actions_row(
        AGENT_ENV_SNAPSHOT_ID.into(),
        copy::AGENT_ENV_FACT_SNAPSHOT.as_str(),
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
        (false, _) => (copy::AGENT_ENV_NO_HOSTS.as_str(), BadgeTone::Neutral),
        (true, true) => (copy::agent_env_approval(true), BadgeTone::Success),
        (true, false) => (copy::agent_env_approval(false), BadgeTone::Warning),
    };
    let approve = model.approval_digest().map(|_| {
        let button = (ButtonKind::Primary, AGENT_ENV_APPROVE_ID, copy::COMMON_APPROVE.as_str());
        action_button(model, button, Action::RequestApproval, on_action)
    });
    [badge(state, tone).into_any_element()].into_iter().chain(approve).collect()
}

pub fn agent_environment_panel(model: &AgentEnvironmentModel, on_action: &Handler) -> AnyElement {
    let body = model.environment.ready().map(|(status, approval)| {
        let prune = (ButtonKind::Danger, AGENT_ENV_PRUNE_ID, copy::AGENT_ENV_PRUNE.as_str());
        let cache = label_actions_row(
            AGENT_ENV_CACHE_ID.into(),
            copy::AGENT_ENV_CACHE.as_str(),
            &copy::ABOUT_ROW_AGENT_CACHE,
            [
                badge(copy::scaled_bytes(status.cache.bytes.into()), BadgeTone::Neutral)
                    .into_any_element(),
                action_button(model, prune, Action::Prune, on_action),
            ],
        );
        let requested = approval_rows(approval);
        let approval_row = label_actions_row(
            AGENT_ENV_HOSTS_ID.into(),
            copy::AGENT_ENV_HOSTS_TITLE.as_str(),
            &copy::ABOUT_ROW_AGENT_HOSTS,
            hosts_controls(model, approval.approved, !requested.is_empty(), on_action),
        );
        let mut facts = vec![
            (copy::AGENT_ENV_FACT_ENTRIES.as_str(), status.cache.entries.to_string()),
            (
                copy::AGENT_ENV_FACT_BUDGET.as_str(),
                copy::scaled_bytes(status.cache.budget_bytes.into()),
            ),
        ];
        if let Some(key) = &status.snapshot_key {
            facts.insert(0, (copy::AGENT_ENV_FACT_KEY.as_str(), escape_control(key)));
        }
        if let Some(digest) = &approval.approval_digest {
            facts.push((copy::AGENT_ENV_FACT_DIGEST.as_str(), escape_control(digest)));
        }
        v_flex()
            .gap_2()
            .child(cache)
            .children(
                facts.into_iter().map(|(label, value)| inspector_field_row(label, value, None)),
            )
            .child(approval_row)
            .children(
                requested.into_iter().map(|(label, value)| inspector_mono_field_row(label, value)),
            )
    });
    v_flex().child(snapshot_row(model, on_action)).children(body).into_any_element()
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
