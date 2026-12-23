use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, px};
use gpui_base::v_flex;
use shared_types::RepositoryAgentChoice;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_press_if, badge, button, meta_text, section_title,
};
use crate::copy;
use crate::element_ids::{AGENT_SETUP_CHECK_ID, AGENT_SETUP_CLOSE_ID, AGENT_SETUP_SELECTOR};
use crate::model::{AgentSetupAction, AgentSetupModel, SetupStep, agent_setup_intro};
use crate::theme;

fn step_row(number: usize, step: &SetupStep, on_action: &ActionHandler<AgentSetupAction>) -> Div {
    let (label, tone) = if step.done {
        (copy::AGENT_SETUP_STEP_DONE, BadgeTone::Success)
    } else {
        (copy::AGENT_SETUP_STEP_TODO, BadgeTone::Warning)
    };
    let actions = step.pages.iter().fold(layout::row(layout::NORMAL), |row, (page, text, id)| {
        row.child(button(
            ButtonKind::Secondary,
            *id,
            *text,
            action_press_if(true, on_action, AgentSetupAction::OpenSettings(*page)),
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
    let body = if model.gaps.ready().is_none() {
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

pub fn agent_setup_guide(
    model: &AgentSetupModel,
    repository_choice_loaded: bool,
    repository_choice: Option<RepositoryAgentChoice>,
    on_action: &ActionHandler<AgentSetupAction>,
) -> Div {
    let frame = v_flex()
        .debug_selector(|| AGENT_SETUP_SELECTOR.to_owned())
        .size_full()
        .p(px(theme::SPACE_16_PX));
    if !repository_choice_loaded {
        return frame.child(
            layout::column(layout::WIDE)
                .max_w(px(theme::AGENT_SETUP_MAX_WIDTH_PX))
                .child(section_title(copy::AGENT_SETUP_TITLE))
                .child(meta_text(copy::AGENT_SETUP_CHECKING))
                .child(layout::row(layout::NORMAL).child(close_button(on_action))),
        );
    }
    if repository_choice == Some(RepositoryAgentChoice::NotAllowed) {
        return frame.child(
            layout::column(layout::WIDE)
                .max_w(px(theme::AGENT_SETUP_MAX_WIDTH_PX))
                .child(section_title(copy::AGENT_SETUP_TITLE))
                .child(meta_text(copy::AGENT_SETUP_NOT_ALLOWED_LINE))
                .child(layout::row(layout::NORMAL).child(close_button(on_action))),
        );
    }
    let steps = model.steps(repository_choice).into_iter().flatten().enumerate();
    let controls = layout::row(layout::NORMAL)
        .child(button(
            ButtonKind::Primary,
            AGENT_SETUP_CHECK_ID,
            copy::AGENT_SETUP_CHECK_AGAIN,
            action_press_if(!model.gaps.loading(), on_action, AgentSetupAction::Recheck),
        ))
        .child(close_button(on_action));
    let content = steps
        .fold(
            layout::column(layout::WIDE)
                .max_w(px(theme::AGENT_SETUP_MAX_WIDTH_PX))
                .child(section_title(copy::AGENT_SETUP_TITLE))
                .child(meta_text(agent_setup_intro(repository_choice))),
            |column, (index, step)| column.child(step_row(index + 1, &step, on_action)),
        )
        .children(explanation_lines(repository_choice))
        .child(readiness_row(model))
        .child(controls);
    frame.child(content)
}
