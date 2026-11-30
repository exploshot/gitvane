use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, caps_title, meta_text};
use crate::copy;
use crate::element_ids::{
    AGENT_MODE_FLOWS_ID, AGENT_MODE_MAP_ID, AGENT_MODE_METRICS_ID, AGENT_MODE_RUNS_ID,
    AGENT_RUNS_NEW_ID,
};
use crate::model::{AgentRunAction, AgentRunsModel, AgentsMode};
use crate::molecules::selectable_tab;
use crate::theme;
use gpui_base::v_flex;

fn mode_id(mode: AgentsMode) -> &'static str {
    match mode {
        AgentsMode::Runs => AGENT_MODE_RUNS_ID,
        AgentsMode::Map => AGENT_MODE_MAP_ID,
        AgentsMode::Metrics => AGENT_MODE_METRICS_ID,
        AgentsMode::Flows => AGENT_MODE_FLOWS_ID,
    }
}

pub fn agent_mode_header(model: &AgentRunsModel, on_action: &ActionHandler<AgentRunAction>) -> Div {
    let mode = model.mode();
    let tabs = AgentsMode::EVERY.into_iter().fold(div().flex().gap_1(), |row, target| {
        row.child(selectable_tab(
            SharedString::from(mode_id(target)),
            target.label(),
            mode == target,
            action_click(on_action, AgentRunAction::SetMode(target)),
        ))
    });
    v_flex()
        .flex_none()
        .gap_2()
        .p(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(caps_title(copy::AGENT_RUNS_TITLE))
                .child(meta_text(copy::agent_runs_active_count(model.active_count())))
                .child(div().flex_1())
                .children((mode == AgentsMode::Runs).then(|| {
                    button(
                        ButtonKind::Primary,
                        AGENT_RUNS_NEW_ID,
                        copy::AGENT_RUNS_NEW,
                        !model.unavailable(),
                        action_click(on_action, AgentRunAction::NewTask),
                    )
                })),
        )
        .children(model.usage_text().map(meta_text))
        .child(tabs)
}
