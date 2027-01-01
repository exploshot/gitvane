use std::rc::Rc;

use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, ButtonKind, TooltipExt, action_press_if, button, meta_text, section_title,
};
use crate::copy;
use crate::element_ids::{AGENT_MODE_FLOWS_ID, AGENT_RUNS_NEW_ID, AGENT_SETUP_REOPEN_ID};
use crate::model::{AgentRunAction, AgentRunsModel, AgentWindow, AgentsMode, AgentsScope};
use crate::molecules::{PickerRow, picker_dropdown};
use crate::theme;

pub fn agent_mode_header(
    model: &AgentRunsModel,
    repository: Option<SharedString>,
    picker: Option<Vec<PickerRow>>,
    refused: Option<SharedString>,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let toolbar = layout::inline(layout::NORMAL)
        .flex_none()
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_8_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(section_title(copy::COMMON_AGENTS))
        .children(repository.map(meta_text))
        .child(div().flex_1());
    let ghost = |id: &'static str, label: &'static str, action: AgentRunAction| {
        button(ButtonKind::Ghost, id, label, action_press_if(true, on_action, action))
    };
    let toolbar = toolbar.child(ghost(
        AGENT_MODE_FLOWS_ID,
        copy::COMMON_FLOWS.as_str(),
        AgentRunAction::SetMode(AgentsMode::Flows),
    ));
    if model.scope() == AgentsScope::AllRepositories {
        let open = Rc::clone(on_action);
        let on_open: ActionHandler<bool> =
            Rc::new(move |shown, cx| open(AgentRunAction::SetRepositoryPicker(shown), cx));
        let pick = Rc::clone(on_action);
        let on_pick: ActionHandler<usize> =
            Rc::new(move |index, cx| pick(AgentRunAction::PickTaskRepository(index), cx));
        return toolbar.child(picker_dropdown(
            AGENT_RUNS_NEW_ID.into(),
            copy::AGENT_RUNS_NEW.into(),
            picker,
            &on_open,
            &on_pick,
        ));
    }
    toolbar
        .child(ghost(
            AGENT_SETUP_REOPEN_ID,
            copy::AGENT_PAGE_REPOSITORY_SETUP.as_str(),
            AgentRunAction::OpenWindow(AgentWindow::Setup),
        ))
        .child(
            button(
                ButtonKind::Primary,
                AGENT_RUNS_NEW_ID,
                copy::AGENT_RUNS_NEW,
                action_press_if(
                    !model.unavailable() && refused.is_none(),
                    on_action,
                    AgentRunAction::NewTask,
                ),
            )
            .when_some(refused, |button, reason| button.hint(reason)),
        )
}
