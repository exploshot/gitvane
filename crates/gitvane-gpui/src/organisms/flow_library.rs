use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, primary_button, search_field,
    section_title,
};
use crate::copy;
use crate::element_ids::{
    FLOW_BACK_ID, FLOW_CREATE_ID, FLOW_DIALOG_CANCEL_ID, FLOW_DIALOG_SELECTOR, FLOW_EMPTY_SELECTOR,
    FLOW_IMPORT_FILE_ID, FLOW_IMPORT_ID, FLOW_IMPORT_SUBMIT_ID, FLOW_IMPORT_TEXT_ID, FLOW_LIST_ID,
    FLOW_NAME_ID, FLOW_NEW_ID, FLOW_SEARCH_ID, FLOW_SELECTED_SELECTOR, flow_action_id,
    flow_row_selector,
};
use crate::model::{FlowAction, FlowField, FlowLibraryModel, flow_state_label};
use crate::molecules::{action_row, empty_state, labeled_input};
use crate::theme;
use shared_types::flow::FlowSummary;

pub fn flow_header_actions(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Option<Div> {
    model.selected().is_none().then(|| {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .child(action_button(
                FLOW_IMPORT_ID,
                copy::FLOWS_IMPORT,
                !model.pending(),
                action_click(on_action, FlowAction::OpenImport),
            ))
            .child(primary_button(
                FLOW_NEW_ID,
                copy::FLOWS_NEW,
                true,
                action_click(on_action, FlowAction::OpenNew),
            ))
    })
}

fn toolbar(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    div().child(
        search_field(
            FLOW_SEARCH_ID,
            model.query(),
            copy::FLOWS_SEARCH_PLACEHOLDER,
            model.focused() == Some(FlowField::Search),
        )
        .on_click(action_click(on_action, FlowAction::Focus(FlowField::Search))),
    )
}

fn cancel_button(action: FlowAction, on_action: &ActionHandler<FlowAction>) -> Stateful<Div> {
    action_button(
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
        .gap_2()
        .child(input)
        .child(div().flex().gap_3().children(actions))
}

fn new_flow_form(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    dialog(
        labeled_input(
            FLOW_NAME_ID,
            copy::FLOW_NAME_PLACEHOLDER,
            model.text(FlowField::NewName),
            copy::FLOW_NAME_PLACEHOLDER,
            model.focused() == Some(FlowField::NewName),
            theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
            action_click(on_action, FlowAction::Focus(FlowField::NewName)),
        ),
        [
            cancel_button(FlowAction::CloseNew, on_action),
            primary_button(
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
            FLOW_IMPORT_TEXT_ID,
            copy::FLOWS_IMPORT_TEXT_LABEL,
            model.text(FlowField::ImportText),
            copy::FLOWS_IMPORT_TEXT_PLACEHOLDER,
            model.focused() == Some(FlowField::ImportText),
            theme::FLOW_IMPORT_TEXT_MIN_HEIGHT_PX,
            action_click(on_action, FlowAction::Focus(FlowField::ImportText)),
        ),
        [
            action_button(
                FLOW_IMPORT_FILE_ID,
                copy::FLOWS_IMPORT_FILE,
                !model.pending(),
                action_click(on_action, FlowAction::PickImportFile),
            ),
            cancel_button(FlowAction::CloseImport, on_action),
            primary_button(
                FLOW_IMPORT_SUBMIT_ID,
                copy::FLOWS_IMPORT,
                model.can_import(),
                action_click(on_action, FlowAction::SubmitImport),
            ),
        ],
    )
}

fn row(summary: &FlowSummary, on_action: &ActionHandler<FlowAction>) -> Div {
    let archive_label = if summary.archived { copy::FLOW_RESTORE } else { copy::FLOW_ARCHIVE };
    let actions = [
        (FlowAction::Open(summary.id.clone()), copy::FLOW_OPEN),
        (FlowAction::Duplicate(summary.id.clone()), copy::FLOW_DUPLICATE),
        (
            FlowAction::SetArchived { id: summary.id.clone(), archived: !summary.archived },
            archive_label,
        ),
    ];
    let id = summary.id.clone();
    let action_id = move |label: &'static str| flow_action_id(&id, label);
    div().px_3().py_2().rounded_md().child(action_row(
        flow_row_selector(&summary.id),
        &summary.name,
        &flow_state_label(summary),
        &actions,
        action_id,
        on_action,
        false,
    ))
}

fn selected_header(summary: &FlowSummary, on_action: &ActionHandler<FlowAction>) -> Div {
    div()
        .debug_selector(|| FLOW_SELECTED_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(div().flex().child(action_button(
            FLOW_BACK_ID,
            copy::FLOWS_BACK,
            true,
            action_click(on_action, FlowAction::Back),
        )))
        .child(section_title(SharedString::from(summary.name.clone())))
        .child(muted_text(flow_state_label(summary)))
}

fn library_body(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Vec<AnyElement> {
    let visible = model.visible();
    let rows: Vec<AnyElement> =
        visible.iter().map(|summary| row(summary, on_action).into_any_element()).collect();
    let list = if rows.is_empty() {
        model.loaded().then(|| {
            empty_state(copy::FLOWS_EMPTY_LIBRARY, None, FLOW_EMPTY_SELECTOR).into_any_element()
        })
    } else {
        Some(
            div()
                .id(FLOW_LIST_ID)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        )
    };
    [
        Some(toolbar(model, on_action).into_any_element()),
        model.creating().then(|| new_flow_form(model, on_action).into_any_element()),
        model.importing().then(|| import_form(model, on_action).into_any_element()),
        list,
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn flow_library(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let body = match model.selected() {
        Some(summary) => vec![selected_header(summary, on_action).into_any_element()],
        None => library_body(model, on_action),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_3()
        .p(gpui::px(theme::PANEL_PADDING_X_PX))
        .children(body)
}
