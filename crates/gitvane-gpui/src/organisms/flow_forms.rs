use gpui::prelude::*;
use gpui::{Div, Stateful, div};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, edit_action, text_input};
use crate::copy;
use crate::element_ids::{
    FLOW_CREATE_ID, FLOW_DIALOG_CANCEL_ID, FLOW_DIALOG_SELECTOR, FLOW_IMPORT_FILE_ID,
    FLOW_IMPORT_SUBMIT_ID, FLOW_IMPORT_TEXT_ID, FLOW_NAME_ID,
};
use crate::model::{FlowAction, FlowField, FlowLibraryModel};
use crate::molecules::labeled_input;
use crate::theme;

fn cancel_button(action: FlowAction, on_action: &ActionHandler<FlowAction>) -> Stateful<Div> {
    button(
        ButtonKind::Secondary,
        FLOW_DIALOG_CANCEL_ID,
        copy::FLOW_DIALOG_CANCEL,
        true,
        action_click(on_action, action),
    )
}

fn dialog(input: Div, actions: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .debug_selector(|| FLOW_DIALOG_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .child(input)
        .child(div().flex().gap_3().children(actions))
}

fn new_flow_form(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    dialog(
        labeled_input(
            copy::FLOW_NAME_PLACEHOLDER,
            text_input(
                FLOW_NAME_ID,
                model.text(FlowField::NewName),
                copy::FLOW_NAME_PLACEHOLDER,
                edit_action(on_action, |text| FlowAction::Edit(FlowField::NewName, text)),
            )
            .on_focus_action(on_action, FlowAction::Focus(FlowField::NewName))
            .on_enter_action(on_action, FlowAction::Create)
            .autofocus(true),
        ),
        [
            cancel_button(FlowAction::CloseNew, on_action),
            button(
                ButtonKind::Primary,
                FLOW_CREATE_ID,
                copy::FLOW_CREATE,
                model.can_create(),
                action_click(on_action, FlowAction::Create),
            ),
        ],
    )
}

fn import_form(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    dialog(
        labeled_input(
            copy::FLOWS_IMPORT_TEXT_LABEL,
            text_input(
                FLOW_IMPORT_TEXT_ID,
                model.text(FlowField::ImportText),
                copy::FLOWS_IMPORT_TEXT_PLACEHOLDER,
                edit_action(on_action, |text| FlowAction::Edit(FlowField::ImportText, text)),
            )
            .multiline(theme::FLOW_IMPORT_TEXT_MIN_HEIGHT_PX)
            .on_focus_action(on_action, FlowAction::Focus(FlowField::ImportText))
            .autofocus(true),
        ),
        [
            button(
                ButtonKind::Secondary,
                FLOW_IMPORT_FILE_ID,
                copy::FLOWS_IMPORT_FILE,
                !model.pending(),
                action_click(on_action, FlowAction::PickImportFile),
            ),
            cancel_button(FlowAction::CloseImport, on_action),
            button(
                ButtonKind::Primary,
                FLOW_IMPORT_SUBMIT_ID,
                copy::FLOWS_IMPORT,
                model.can_import(),
                action_click(on_action, FlowAction::SubmitImport),
            ),
        ],
    )
}

pub fn flow_forms(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> impl Iterator<Item = Div> {
    [
        model.creating().then(|| new_flow_form(model, on_action)),
        model.importing().then(|| import_form(model, on_action)),
    ]
    .into_iter()
    .flatten()
}
