use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, caps_title, meta_text, press_if,
};
use crate::copy;
use crate::element_ids::{
    AGENT_MODE_FLOWS_ID, AGENT_MODE_MAP_ID, AGENT_MODE_METRICS_ID, AGENT_MODE_RUNS_ID,
    AGENT_RUNS_NEW_ID, AGENT_SETUP_REOPEN_ID,
};
use crate::model::{AgentRunAction, AgentRunsModel, AgentsMode, RunGroup};
use crate::molecules::selectable_tab;
use crate::theme;

fn mode_id(mode: AgentsMode) -> &'static str {
    match mode {
        AgentsMode::Runs => AGENT_MODE_RUNS_ID,
        AgentsMode::Map => AGENT_MODE_MAP_ID,
        AgentsMode::Metrics => AGENT_MODE_METRICS_ID,
        AgentsMode::Flows => AGENT_MODE_FLOWS_ID,
    }
}

pub fn agent_mode_header(
    model: &AgentRunsModel,
    repository: Option<SharedString>,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let mode = model.mode();
    let tabs = AgentsMode::EVERY.into_iter().fold(layout::row(layout::COMPACT), |row, target| {
        row.child(selectable_tab(
            SharedString::from(mode_id(target)),
            target.label(),
            mode == target,
            action_click(on_action, AgentRunAction::SetMode(target)),
        ))
    });
    let toolbar = layout::inline(layout::NORMAL)
        .child(caps_title(copy::AGENT_RUNS_TITLE))
        .children(repository.map(meta_text))
        .child(meta_text(copy::agent_runs_ledger(
            model.runs().len(),
            model.group_count(RunGroup::Active),
            model.group_count(RunGroup::NeedsYou),
            model.group_count(RunGroup::Queued),
        )))
        .children(model.usage_text().map(meta_text))
        .child(div().flex_1())
        .children((mode == AgentsMode::Runs).then(|| {
            button(
                ButtonKind::Ghost,
                AGENT_SETUP_REOPEN_ID,
                copy::AGENT_SETUP_REOPEN,
                press_if(true, action_click(on_action, AgentRunAction::OpenSetup)),
            )
        }))
        .children((mode == AgentsMode::Runs).then(|| {
            button(
                ButtonKind::Primary,
                AGENT_RUNS_NEW_ID,
                copy::AGENT_RUNS_NEW,
                press_if(!model.unavailable(), action_click(on_action, AgentRunAction::NewTask)),
            )
        }));
    v_flex().flex_none().gap_2().p(px(theme::SPACE_8_PX)).child(toolbar).child(tabs)
}
