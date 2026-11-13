use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, primary_button, search_field,
    section_title, text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_CREATE_ID, FLOW_DIALOG_CANCEL_ID, FLOW_DIALOG_SELECTOR, FLOW_EMPTY_SELECTOR,
    FLOW_IMPORT_ID, FLOW_IMPORT_SUBMIT_ID, FLOW_IMPORT_TEXT_ID, FLOW_LIST_ID, FLOW_NAME_ID,
    FLOW_NEW_ID, FLOW_SEARCH_ID, FLOW_SELECTED_SELECTOR, flow_action_id, flow_row_selector,
};
use crate::model::{
    FlowAction, FlowDialog, FlowField, FlowLibraryModel, flow_duplicate_name, flow_state_label,
};
use crate::molecules::{action_row, empty_state};
use crate::theme;
use shared_types::flow::FlowSummary;

fn toolbar(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let search = search_field(
        FLOW_SEARCH_ID,
        model.query(),
        copy::FLOWS_SEARCH_PLACEHOLDER,
        model.focused() == Some(FlowField::Search),
    )
    .on_click(action_click(on_action, FlowAction::Focus(FlowField::Search)));
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w_0().child(search))
        .child(action_button(
            FLOW_IMPORT_ID,
            copy::FLOWS_IMPORT,
            true,
            action_click(on_action, FlowAction::OpenDialog(FlowDialog::Import)),
        ))
        .child(primary_button(
            FLOW_NEW_ID,
            copy::FLOWS_NEW,
            true,
            action_click(on_action, FlowAction::OpenDialog(FlowDialog::New)),
        ))
}

fn dialog(
    model: &FlowLibraryModel,
    kind: FlowDialog,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let (field, input, submit) = match kind {
        FlowDialog::New => (
            FlowField::NewName,
            text_input(
                FLOW_NAME_ID,
                model.text(FlowField::NewName),
                copy::FLOW_NAME_PLACEHOLDER,
                model.focused() == Some(FlowField::NewName),
                theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
            ),
            primary_button(
                FLOW_CREATE_ID,
                copy::FLOW_CREATE,
                true,
                action_click(on_action, FlowAction::SubmitDialog),
            ),
        ),
        FlowDialog::Import => (
            FlowField::ImportText,
            text_input(
                FLOW_IMPORT_TEXT_ID,
                model.text(FlowField::ImportText),
                copy::FLOW_IMPORT_PLACEHOLDER,
                model.focused() == Some(FlowField::ImportText),
                theme::SOURCE_EDITOR_MIN_HEIGHT_PX,
            ),
            primary_button(
                FLOW_IMPORT_SUBMIT_ID,
                copy::FLOW_IMPORT_SUBMIT,
                true,
                action_click(on_action, FlowAction::SubmitDialog),
            ),
        ),
    };
    div()
        .debug_selector(|| FLOW_DIALOG_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(input.on_click(action_click(on_action, FlowAction::Focus(field))))
        .child(div().flex().gap_3().child(submit).child(action_button(
            FLOW_DIALOG_CANCEL_ID,
            copy::FLOW_DIALOG_CANCEL,
            true,
            action_click(on_action, FlowAction::CloseDialog),
        )))
}

fn row(summary: &FlowSummary, selected: bool, on_action: &ActionHandler<FlowAction>) -> Div {
    let archive_label = if summary.archived { copy::FLOW_RESTORE } else { copy::FLOW_ARCHIVE };
    let actions = [
        (FlowAction::Open(summary.id.clone()), copy::FLOW_OPEN),
        (
            FlowAction::Duplicate { id: summary.id.clone(), name: flow_duplicate_name(summary) },
            copy::FLOW_DUPLICATE,
        ),
        (
            FlowAction::SetArchived { id: summary.id.clone(), archived: !summary.archived },
            archive_label,
        ),
    ];
    let id = summary.id.clone();
    let action_id = move |label: &'static str| flow_action_id(&id, label);
    div()
        .px_3()
        .py_2()
        .rounded_md()
        .when(selected, |row| row.bg(rgb(theme::palette().surface_raised)))
        .child(action_row(
            flow_row_selector(&summary.id),
            &summary.name,
            &flow_state_label(summary),
            &actions,
            action_id,
            on_action,
        ))
}

fn selected_header(summary: &FlowSummary) -> Div {
    div()
        .debug_selector(|| FLOW_SELECTED_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(SharedString::from(summary.name.clone())))
        .child(muted_text(flow_state_label(summary)))
}

pub fn flow_library(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let visible = model.visible();
    let selected_id = model.selected().map(|summary| summary.id.as_str());
    let rows: Vec<AnyElement> = visible
        .iter()
        .map(|summary| {
            row(summary, selected_id == Some(summary.id.as_str()), on_action).into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_3()
        .p(gpui::px(theme::PANEL_PADDING_X_PX))
        .child(toolbar(model, on_action))
        .children(model.dialog().map(|kind| dialog(model, kind, on_action)))
        .children(model.selected().map(selected_header))
        .child(if rows.is_empty() {
            empty_state(copy::FLOWS_EMPTY_LIBRARY, None, FLOW_EMPTY_SELECTOR).into_any_element()
        } else {
            div()
                .id(FLOW_LIST_ID)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element()
        })
}
