use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};
use gpui_base::v_flex;
use shared_types::RepositoryAgentChoice;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_press_if, badge, button, meta_text, section_title,
};
use crate::copy;
use crate::element_ids::{AGENT_SETUP_CHECK_ID, AGENT_SETUP_CLOSE_ID, AGENT_SETUP_SELECTOR};
use crate::model::{
    AgentSetupAction, AgentSetupModel, ChoiceLoad, SetupStep, SetupStepState, agent_setup_intro,
};
use crate::theme;

fn step_row(number: usize, step: &SetupStep, on_action: &ActionHandler<AgentSetupAction>) -> Div {
    let (label, tone) = match step.state {
        SetupStepState::Checking => (copy::AGENT_SETUP_STEP_CHECKING, BadgeTone::Neutral),
        SetupStepState::Unknown => (copy::AGENT_SETUP_STEP_UNKNOWN, BadgeTone::Neutral),
        SetupStepState::Done => (copy::AGENT_SETUP_STEP_DONE, BadgeTone::Success),
        SetupStepState::Missing => (copy::AGENT_SETUP_STEP_TODO, BadgeTone::Warning),
    };
    let actions =
        step.actions.iter().fold(layout::row(layout::NORMAL), |row, (action, text, id)| {
            row.child(button(
                ButtonKind::Secondary,
                *id,
                *text,
                action_press_if(true, on_action, *action),
            ))
        });
    layout::column(layout::NORMAL)
        .child(
            layout::inline(layout::NORMAL)
                .child(section_title(SharedString::from(format!("{number}. {}", step.title))))
                .child(badge(label, tone)),
        )
        .child(meta_text(step.detail))
        .child(actions)
}

fn readiness_row(model: &AgentSetupModel) -> Div {
    let missing = model.missing_lines();
    let body = if model.gaps.ready().is_none() && !model.gaps.loading() {
        v_flex().child(meta_text(copy::AGENT_SETUP_NOT_CHECKED))
    } else if model.gaps.ready().is_none() {
        v_flex().child(meta_text(copy::AGENT_SETUP_CHECKING))
    } else if missing.is_empty() {
        v_flex().child(meta_text(copy::AGENT_SETUP_READY))
    } else {
        missing.into_iter().fold(v_flex(), |lines, line| lines.child(meta_text(line)))
    };
    layout::column(layout::NORMAL).child(section_title(copy::AGENT_SETUP_STEP_READY)).child(body)
}

fn close_button(on_action: &ActionHandler<AgentSetupAction>) -> impl IntoElement {
    button(
        ButtonKind::Ghost,
        AGENT_SETUP_CLOSE_ID,
        copy::AGENT_SETUP_CLOSE,
        action_press_if(true, on_action, AgentSetupAction::Close),
    )
}

fn explanation_lines(repository_choice: Option<RepositoryAgentChoice>) -> Option<Div> {
    match repository_choice {
        Some(RepositoryAgentChoice::InMicroVm) => Some(
            layout::column(layout::COMPACT)
                .child(meta_text(copy::GUEST_IMAGE_EXPLANATION))
                .child(meta_text(copy::GUEST_LAYER_EXPLANATION)),
        ),
        None => Some(
            layout::column(layout::COMPACT).child(meta_text(copy::AGENT_SETUP_CHOICE_PENDING_NOTE)),
        ),
        Some(RepositoryAgentChoice::OnThisComputer | RepositoryAgentChoice::NotAllowed) => None,
    }
}

fn title_row(can_check: bool, on_action: &ActionHandler<AgentSetupAction>) -> Div {
    layout::inline(layout::NORMAL)
        .child(div().flex_1().child(section_title(copy::AGENT_SETUP_TITLE)))
        .child(button(
            ButtonKind::Primary,
            AGENT_SETUP_CHECK_ID,
            copy::AGENT_SETUP_CHECK_AGAIN,
            action_press_if(can_check, on_action, AgentSetupAction::Recheck),
        ))
        .child(close_button(on_action))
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
        .child(title_row(can_check, on_action));
    let content = match (choice_load, repository_choice) {
        (ChoiceLoad::Loading, _) => content.child(meta_text(copy::AGENT_SETUP_CHECKING)),
        (ChoiceLoad::Failed, _) => content.child(meta_text(copy::AGENT_SETUP_NOT_CHECKED)),
        (ChoiceLoad::Loaded, Some(RepositoryAgentChoice::NotAllowed)) => {
            content.child(meta_text(copy::AGENT_SETUP_NOT_ALLOWED_LINE))
        }
        (ChoiceLoad::Loaded, choice) => model
            .steps(choice)
            .iter()
            .enumerate()
            .fold(content.child(meta_text(agent_setup_intro(choice))), |column, (index, step)| {
                column.child(step_row(index + 1, step, on_action))
            })
            .children(explanation_lines(choice))
            .child(readiness_row(model)),
    };
    v_flex()
        .debug_selector(|| AGENT_SETUP_SELECTOR.to_owned())
        .size_full()
        .p(px(theme::SPACE_16_PX))
        .child(content)
}
