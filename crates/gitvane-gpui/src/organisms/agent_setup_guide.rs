use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, div, px};
use gpui_base::v_flex;
use shared_types::RepositoryAgentChoice;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_press_if, badge, button, info_hint, meta_text,
    section_title,
};
use crate::copy;
use crate::element_ids::{
    AGENT_SETUP_CHECK_ID, AGENT_SETUP_DENIED_ID, AGENT_SETUP_HINT_ID, AGENT_SETUP_SELECTOR,
    agent_setup_step_id,
};
use crate::model::{AgentSetupAction, AgentSetupModel, ChoiceLoad, SetupStep, SetupStepState};
use crate::molecules::label_actions_row;
use crate::theme;

fn step_row(number: usize, step: &SetupStep, on_action: &ActionHandler<AgentSetupAction>) -> Div {
    let (label, tone) = match step.state {
        SetupStepState::Checking => (copy::AGENT_SETUP_STEP_CHECKING, BadgeTone::Neutral),
        SetupStepState::Unknown => (copy::AGENT_SETUP_STEP_UNKNOWN, BadgeTone::Neutral),
        SetupStepState::Done => (copy::AGENT_SETUP_STEP_DONE, BadgeTone::Success),
        SetupStepState::Missing => (copy::AGENT_SETUP_STEP_TODO, BadgeTone::Warning),
    };
    let actions = step.actions.iter().map(|(action, text, id)| {
        let click = action_press_if(true, on_action, *action);
        button(ButtonKind::Secondary, *id, *text, click).into_any_element()
    });
    let controls = [badge(label, tone).into_any_element()].into_iter().chain(actions);
    label_actions_row(agent_setup_step_id(number), step.title, step.about, controls)
}

fn explanation(
    repository_choice: Option<RepositoryAgentChoice>,
) -> Option<&'static [&'static str]> {
    match repository_choice {
        Some(RepositoryAgentChoice::InMicroVm) => Some(copy::AGENT_SETUP_GUEST_ABOUT),
        None => Some(copy::AGENT_SETUP_PENDING_ABOUT),
        Some(RepositoryAgentChoice::OnThisComputer | RepositoryAgentChoice::NotAllowed) => None,
    }
}

fn title_row(
    can_check: bool,
    about: Option<&'static [&'static str]>,
    on_action: &ActionHandler<AgentSetupAction>,
) -> Div {
    let hint =
        about.map(|paragraphs| info_hint(AGENT_SETUP_HINT_ID, copy::AGENT_SETUP_TITLE, paragraphs));
    layout::inline(layout::NORMAL)
        .child(section_title(copy::AGENT_SETUP_TITLE))
        .children(hint)
        .child(div().flex_1())
        .child(button(
            ButtonKind::Primary,
            AGENT_SETUP_CHECK_ID,
            copy::AGENT_SETUP_CHECK_AGAIN,
            action_press_if(can_check, on_action, AgentSetupAction::Recheck),
        ))
}

pub fn agent_setup_guide(
    model: &AgentSetupModel,
    choice_load: ChoiceLoad,
    repository_choice: Option<RepositoryAgentChoice>,
    on_action: &ActionHandler<AgentSetupAction>,
) -> Div {
    let can_check = match choice_load {
        ChoiceLoad::Loading => false,
        ChoiceLoad::Failed => true,
        ChoiceLoad::Loaded => !model.gaps.loading(),
    };
    let content = layout::column(layout::WIDE)
        .max_w(px(theme::AGENT_SETUP_MAX_WIDTH_PX))
        .child(title_row(can_check, explanation(repository_choice), on_action));
    let content = match (choice_load, repository_choice) {
        (ChoiceLoad::Loading, _) => content.child(meta_text(copy::AGENT_SETUP_CHECKING)),
        (ChoiceLoad::Failed, _) => content.child(meta_text(copy::AGENT_SETUP_STEP_UNKNOWN)),
        (ChoiceLoad::Loaded, Some(RepositoryAgentChoice::NotAllowed)) => {
            let state = badge(copy::AGENT_SETUP_NOT_ALLOWED, BadgeTone::Warning);
            content.child(label_actions_row(
                AGENT_SETUP_DENIED_ID.into(),
                copy::AGENT_SETUP_AGENTS,
                &copy::ABOUT_ROW_AGENT_DENIED,
                [state.into_any_element()],
            ))
        }
        (ChoiceLoad::Loaded, choice) => {
            model.steps(choice).iter().enumerate().fold(content, |column, (index, step)| {
                column.child(step_row(index + 1, step, on_action))
            })
        }
    };
    v_flex()
        .debug_selector(|| AGENT_SETUP_SELECTOR.to_owned())
        .size_full()
        .p(px(theme::SPACE_16_PX))
        .child(content)
}
