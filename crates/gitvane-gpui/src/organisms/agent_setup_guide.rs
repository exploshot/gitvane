use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, badge, button, meta_text, press_if,
    section_title,
};
use crate::copy;
use crate::element_ids::{AGENT_SETUP_CHECK_ID, AGENT_SETUP_CLOSE_ID, AGENT_SETUP_SELECTOR};
use crate::model::{AgentSetupAction, AgentSetupModel, SetupStep};
use crate::theme;

fn step_row(
    number: usize,
    step: &SetupStep,
    on_action: &ActionHandler<AgentSetupAction>,
) -> Div {
    let (label, tone) = if step.done {
        (copy::AGENT_SETUP_STEP_DONE, BadgeTone::Success)
    } else {
        (copy::AGENT_SETUP_STEP_TODO, BadgeTone::Warning)
    };
    let actions = step.pages.iter().fold(div().flex().gap_2(), |row, (page, text, id)| {
        row.child(button(
            ButtonKind::Secondary,
            *id,
            *text,
            press_if(true, action_click(on_action, AgentSetupAction::OpenSettings(*page))),
        ))
    });
    v_flex()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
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
    v_flex().gap_2().child(section_title(copy::AGENT_SETUP_STEP_READY)).child(body)
}

pub fn agent_setup_guide(
    model: &AgentSetupModel,
    on_action: &ActionHandler<AgentSetupAction>,
) -> Div {
    let steps = model.steps().into_iter().flatten().enumerate();
    let explanations = v_flex()
        .gap_1()
        .child(meta_text(copy::GUEST_IMAGE_EXPLANATION))
        .child(meta_text(copy::GUEST_LAYER_EXPLANATION));
    let controls = div()
        .flex()
        .gap_2()
        .child(button(
            ButtonKind::Primary,
            AGENT_SETUP_CHECK_ID,
            copy::AGENT_SETUP_CHECK_AGAIN,
            press_if(!model.gaps.loading(), action_click(on_action, AgentSetupAction::Recheck)),
        ))
        .child(button(
            ButtonKind::Ghost,
            AGENT_SETUP_CLOSE_ID,
            copy::AGENT_SETUP_CLOSE,
            press_if(true, action_click(on_action, AgentSetupAction::Close)),
        ));
    let content = steps
        .fold(
            v_flex()
                .gap_4()
                .max_w(px(theme::AGENT_SETUP_MAX_WIDTH_PX))
                .child(section_title(copy::AGENT_SETUP_TITLE))
                .child(meta_text(copy::AGENT_SETUP_INTRO)),
            |column, (index, step)| column.child(step_row(index + 1, &step, on_action)),
        )
        .child(explanations)
        .child(readiness_row(model))
        .child(controls);
    div()
        .debug_selector(|| AGENT_SETUP_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .size_full()
        .p(px(theme::SPACE_16_PX))
        .child(content)
}
