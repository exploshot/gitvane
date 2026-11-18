use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, primary_button, section_title,
    toolbar_tab,
};
use crate::copy;
use crate::element_ids::{
    FLOW_BACK_ID, FLOW_OVERVIEW_SELECTOR, FLOW_RUN_ID, FLOW_SELECTED_SELECTOR,
    FLOW_TAB_OVERVIEW_ID, FLOW_WORKSPACE_SELECTOR,
};
use crate::model::{FlowAction, FlowLibraryModel, flow_detail_rows, flow_state_label};
use crate::molecules::{flow_step_row, inspector_field_row};
use shared_types::flow::{FlowRecord, FlowSummary};

fn header(summary: &FlowSummary, run_enabled: bool, on_action: &ActionHandler<FlowAction>) -> Div {
    div()
        .debug_selector(|| FLOW_SELECTED_SELECTOR.to_owned())
        .flex()
        .items_start()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap_1()
                .child(div().flex().child(action_button(
                    FLOW_BACK_ID,
                    copy::AGENTS_SURFACE_FLOWS,
                    true,
                    action_click(on_action, FlowAction::Back),
                )))
                .child(section_title(SharedString::from(summary.name.clone())))
                .child(muted_text(flow_state_label(summary))),
        )
        .child(div().flex_shrink_0().child(primary_button(
            FLOW_RUN_ID,
            copy::FLOW_RUN,
            run_enabled,
            action_click(on_action, FlowAction::OpenRun),
        )))
}

fn tab_strip() -> Div {
    div().flex().gap_1().child(
        toolbar_tab(div().id(FLOW_TAB_OVERVIEW_ID), true)
            .debug_selector(|| FLOW_TAB_OVERVIEW_ID.to_owned())
            .child(copy::FLOW_TAB_OVERVIEW),
    )
}

fn overview(record: &FlowRecord) -> Stateful<Div> {
    div()
        .id(FLOW_OVERVIEW_SELECTOR)
        .debug_selector(|| FLOW_OVERVIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap_2()
        .child(section_title(copy::FLOW_DETAILS_TITLE))
        .children(
            flow_detail_rows(record)
                .into_iter()
                .map(|row| inspector_field_row(row.label, row.value, None)),
        )
        .child(section_title(copy::FLOW_STEPS_TITLE))
        .children(
            record
                .draft
                .nodes
                .iter()
                .enumerate()
                .map(|(index, node)| flow_step_row(index + 1, node.label.clone())),
        )
}

pub fn flow_workspace(
    model: &FlowLibraryModel,
    summary: &FlowSummary,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let run_enabled = model.record().is_some_and(|record| !record.versions.is_empty());
    div()
        .debug_selector(|| FLOW_WORKSPACE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(header(summary, run_enabled, on_action))
        .child(tab_strip())
        .children(model.record().map(overview))
}
