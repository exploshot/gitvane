use gpui::prelude::*;
use gpui::{AnyElement, Div, deferred, div};

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, action_click, button, edit_action, muted_text,
    section_title, surface, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_RUN_BRANCH_ID, FLOW_RUN_BRIEF_ID, FLOW_RUN_CANCEL_ID, FLOW_RUN_DIALOG_SELECTOR,
    FLOW_RUN_PLAN_ID, FLOW_RUN_PLAN_TOGGLE_ID, FLOW_RUN_REPOSITORY_ID, FLOW_RUN_START_ID,
    FLOW_RUN_TITLE_ID,
};
use crate::model::{FlowAction, FlowField, FlowLibraryModel, RunField};
use crate::molecules::labeled_input;
use crate::organisms::modal_frame;
use crate::theme;

struct RunFieldSpec {
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    min_height_px: f32,
    field: RunField,
}

const TITLE_FIELD: RunFieldSpec = RunFieldSpec {
    id: FLOW_RUN_TITLE_ID,
    label: copy::FLOW_RUN_TITLE_LABEL,
    placeholder: copy::FLOW_RUN_TITLE_PLACEHOLDER,
    min_height_px: theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
    field: RunField::Title,
};

const BRIEF_FIELD: RunFieldSpec = RunFieldSpec {
    id: FLOW_RUN_BRIEF_ID,
    label: copy::FLOW_RUN_BRIEF_LABEL,
    placeholder: copy::FLOW_RUN_BRIEF_PLACEHOLDER,
    min_height_px: theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX,
    field: RunField::Brief,
};

const BRANCH_FIELD: RunFieldSpec = RunFieldSpec {
    id: FLOW_RUN_BRANCH_ID,
    label: copy::FLOW_RUN_BRANCH_LABEL,
    placeholder: copy::FLOW_RUN_BRANCH_LABEL,
    min_height_px: theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
    field: RunField::TargetBranch,
};

const PLAN_FIELD: RunFieldSpec = RunFieldSpec {
    id: FLOW_RUN_PLAN_ID,
    label: copy::FLOW_RUN_PLAN_LABEL,
    placeholder: copy::FLOW_RUN_PLAN_PLACEHOLDER,
    min_height_px: theme::FLOW_RUN_PLAN_MIN_HEIGHT_PX,
    field: RunField::Plan,
};

fn run_field(
    spec: &RunFieldSpec,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let field = FlowField::Run(spec.field);
    labeled_input(
        spec.label,
        text_input(
            spec.id,
            model.text(field),
            spec.placeholder,
            edit_action(on_action, move |text| FlowAction::Edit(field, text)),
        )
        .multiline_when(field.multiline(), spec.min_height_px)
        .on_focus_action(on_action, FlowAction::Focus(field)),
    )
}

fn repository_choices(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let selected = model.run().repository();
    let buttons = model.repositories().iter().enumerate().map(|(index, choice)| {
        let on_click = action_click(on_action, FlowAction::SelectRepository(index));
        if selected == Some(choice.path.as_path()) {
            button(
                ButtonKind::Primary,
                (FLOW_RUN_REPOSITORY_ID, index),
                choice.label.clone(),
                true,
                on_click,
            )
            .into_any_element()
        } else {
            button(
                ButtonKind::Secondary,
                (FLOW_RUN_REPOSITORY_ID, index),
                choice.label.clone(),
                true,
                on_click,
            )
            .into_any_element()
        }
    });
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(muted_text(copy::FLOW_RUN_REPOSITORY_LABEL))
        .child(div().flex().flex_wrap().gap_2().children(buttons))
}

fn run_panel(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let plan_open = model.run().plan_open();
    surface(SurfaceVariant::Menu)
        .debug_selector(|| FLOW_RUN_DIALOG_SELECTOR.to_owned())
        .gap_2()
        .child(section_title(copy::FLOW_RUN))
        .child(repository_choices(model, on_action))
        .child(run_field(&TITLE_FIELD, model, on_action))
        .child(run_field(&BRIEF_FIELD, model, on_action))
        .child(run_field(&BRANCH_FIELD, model, on_action))
        .child(text_action(
            FLOW_RUN_PLAN_TOGGLE_ID,
            copy::FLOW_RUN_ADD_PLAN,
            true,
            action_click(on_action, FlowAction::TogglePlan),
        ))
        .children(plan_open.then(|| run_field(&PLAN_FIELD, model, on_action)))
        .children(model.start_blocker().map(muted_text))
        .child(
            div()
                .flex()
                .justify_end()
                .gap_3()
                .child(button(
                    ButtonKind::Secondary,
                    FLOW_RUN_CANCEL_ID,
                    copy::FLOW_DIALOG_CANCEL,
                    true,
                    action_click(on_action, FlowAction::CloseRun),
                ))
                .child(button(
                    ButtonKind::Primary,
                    FLOW_RUN_START_ID,
                    copy::FLOW_RUN_START,
                    model.can_start(),
                    action_click(on_action, FlowAction::StartRun),
                )),
        )
}

pub fn flow_run_dialog(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    model.run().is_open().then(|| {
        deferred(modal_frame(run_panel(model, on_action)).bg(theme::MODAL_SCRIM.rgba()))
            .with_priority(1)
            .into_any_element()
    })
}
