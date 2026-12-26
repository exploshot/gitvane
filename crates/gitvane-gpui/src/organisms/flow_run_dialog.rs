use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, action_click, action_press, action_press_if, button,
    edit_action, muted_text, press, secondary_button, section_title, surface, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_RUN_BRANCH_ID, FLOW_RUN_BRIEF_ID, FLOW_RUN_CANCEL_ID, FLOW_RUN_DIALOG_SELECTOR,
    FLOW_RUN_ISOLATION_ID, FLOW_RUN_PLAN_ID, FLOW_RUN_PLAN_TOGGLE_ID, FLOW_RUN_REPOSITORY_ID,
    FLOW_RUN_START_ID, FLOW_RUN_TITLE_ID,
};
use crate::model::{FlowAction, FlowField, FlowLibraryModel, RunField};
use crate::molecules::labeled_input;
use crate::organisms::scrim_modal;
use crate::theme;

fn run_field(
    field: RunField,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let (id, label, placeholder, min_height_px) = match field {
        RunField::Title => (
            FLOW_RUN_TITLE_ID,
            copy::FLOW_RUN_TITLE_LABEL,
            copy::FLOW_RUN_TITLE_PLACEHOLDER,
            theme::sized(theme::CONTROL_H_PX),
        ),
        RunField::Brief => (
            FLOW_RUN_BRIEF_ID,
            copy::FLOW_RUN_BRIEF_LABEL,
            copy::FLOW_RUN_BRIEF_PLACEHOLDER,
            theme::FLOW_RUN_BRIEF_MIN_HEIGHT_PX,
        ),
        RunField::TargetBranch => (
            FLOW_RUN_BRANCH_ID,
            copy::FLOW_RUN_BRANCH_LABEL,
            copy::FLOW_RUN_BRANCH_LABEL,
            theme::sized(theme::CONTROL_H_PX),
        ),
        RunField::Plan => (
            FLOW_RUN_PLAN_ID,
            copy::FLOW_RUN_PLAN_LABEL,
            copy::FLOW_RUN_PLAN_PLACEHOLDER,
            theme::FLOW_RUN_PLAN_MIN_HEIGHT_PX,
        ),
    };
    let field = FlowField::Run(field);
    labeled_input(
        label,
        text_input(
            id,
            model.text(field),
            placeholder,
            edit_action(on_action, move |text| FlowAction::Edit(field, text)),
        )
        .multiline_when(field.multiline(), min_height_px)
        .on_focus_action(on_action, FlowAction::Focus(field)),
    )
}

pub(super) fn repository_choices(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let selected = model.run().repository();
    let buttons = model.repositories().iter().enumerate().map(|(index, choice)| {
        let on_click = action_click(on_action, FlowAction::SelectRepository(index));
        let kind = if selected == Some(choice.path.as_path()) {
            ButtonKind::Pressed
        } else {
            ButtonKind::Secondary
        };
        button(kind, (FLOW_RUN_REPOSITORY_ID, index), choice.label.clone(), press(on_click))
            .into_any_element()
    });
    layout::column(layout::COMPACT)
        .child(muted_text(copy::FLOW_RUN_REPOSITORY_LABEL))
        .child(layout::wrap(layout::NORMAL).children(buttons))
}

fn run_panel(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let plan_open = model.run().plan_open();
    surface(SurfaceVariant::Menu)
        .debug_selector(|| FLOW_RUN_DIALOG_SELECTOR.to_owned())
        .gap_2()
        .child(section_title(copy::FLOW_RUN))
        .child(repository_choices(model, on_action))
        .children(
            [RunField::Title, RunField::Brief, RunField::TargetBranch]
                .map(|field| run_field(field, model, on_action)),
        )
        .child(text_action(
            FLOW_RUN_PLAN_TOGGLE_ID,
            copy::FLOW_RUN_ADD_PLAN,
            action_press(on_action, FlowAction::TogglePlan),
        ))
        .children(plan_open.then(|| run_field(RunField::Plan, model, on_action)))
        .children(model.spending_notice().map(muted_text))
        .children(model.start_blocker().map(muted_text))
        .children(model.needs_guest().then(|| {
            secondary_button(
                FLOW_RUN_ISOLATION_ID,
                copy::FLOW_ISOLATION_PREPARE_GUEST,
                action_click(on_action, FlowAction::PrepareGuest),
            )
        }))
        .child(
            div()
                .flex()
                .justify_end()
                .gap_3()
                .child(secondary_button(
                    FLOW_RUN_CANCEL_ID,
                    copy::CANCEL,
                    action_click(on_action, FlowAction::CloseRun),
                ))
                .child(button(
                    ButtonKind::Primary,
                    FLOW_RUN_START_ID,
                    copy::FLOW_RUN_START,
                    action_press_if(model.can_start(), on_action, FlowAction::StartRun),
                )),
        )
}

pub fn flow_run_dialog(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    model.run().is_open().then(|| scrim_modal(run_panel(model, on_action)))
}
