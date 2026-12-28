use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, ButtonKind, action_press_if, button, meta_text, section_title};
use crate::copy;
use crate::element_ids::{
    AGENT_MODE_FLOWS_ID, AGENT_MODE_RUNS_ID, AGENT_RUNS_NEW_ID, AGENT_SETUP_REOPEN_ID,
};
use crate::model::{AgentRunAction, AgentRunsModel, AgentWindow, AgentsMode};
use crate::theme;

pub fn agent_mode_header(
    model: &AgentRunsModel,
    repository: Option<SharedString>,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let toolbar = layout::inline(layout::NORMAL)
        .flex_none()
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_8_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(section_title(copy::AGENT_RUNS_TITLE))
        .children(repository.map(meta_text))
        .child(div().flex_1());
    let ghost = |id: &'static str, label: &'static str, action: AgentRunAction| {
        button(ButtonKind::Ghost, id, label, action_press_if(true, on_action, action))
    };
    if model.mode() == AgentsMode::Flows {
        return toolbar.child(ghost(
            AGENT_MODE_RUNS_ID,
            copy::AGENT_PAGE_BACK_TO_RUNS,
            AgentRunAction::SetMode(AgentsMode::Runs),
        ));
    }
    toolbar
        .child(ghost(
            AGENT_MODE_FLOWS_ID,
            copy::AGENT_RUNS_MODE_FLOWS,
            AgentRunAction::SetMode(AgentsMode::Flows),
        ))
        .child(ghost(
            AGENT_SETUP_REOPEN_ID,
            copy::AGENT_PAGE_REPOSITORY_SETUP,
            AgentRunAction::OpenWindow(AgentWindow::Setup),
        ))
        .child(button(
            ButtonKind::Primary,
            AGENT_RUNS_NEW_ID,
            copy::AGENT_RUNS_NEW,
            action_press_if(!model.unavailable(), on_action, AgentRunAction::NewTask),
        ))
}
