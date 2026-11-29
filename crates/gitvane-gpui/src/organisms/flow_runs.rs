use gpui::prelude::*;
use gpui::{Div, Stateful, div};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button};
use crate::copy;
use crate::element_ids::{
    FLOW_RUNS_EMPTY_SELECTOR, FLOW_RUNS_LIST_ID, FLOW_RUNS_REFRESH_ID, FLOW_RUNS_SELECTOR,
    flow_run_filter_id,
};
use crate::model::{FlowAction, FlowLibraryModel, RunFilter};
use crate::molecules::{empty_state, flow_run_header, flow_run_row, selectable_tab};
use gpui_base::v_flex;

fn toolbar(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let active = model.runs().filter();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .child(div().flex().gap_1().children(RunFilter::EVERY.into_iter().map(|filter| {
            selectable_tab(
                flow_run_filter_id(filter.label()),
                filter.label(),
                filter == active,
                action_click(on_action, FlowAction::SetRunFilter(filter)),
            )
        })))
        .child(button(
            ButtonKind::Secondary,
            FLOW_RUNS_REFRESH_ID,
            copy::FLOW_RUNS_REFRESH,
            true,
            action_click(on_action, FlowAction::RefreshRuns),
        ))
}

fn empty(model: &FlowLibraryModel, has_version: bool) -> Div {
    let line = if model.runs().count() == 0 {
        copy::FLOW_RUNS_EMPTY
    } else {
        copy::FLOW_RUNS_EMPTY_FILTERED
    };
    let hint =
        if has_version { copy::FLOW_RUNS_EMPTY_HINT } else { copy::FLOW_RUNS_EMPTY_NEEDS_VERSION };
    empty_state(line, Some(hint), FLOW_RUNS_EMPTY_SELECTOR)
}

pub fn flow_runs(
    model: &FlowLibraryModel,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    let runs = model.runs();
    let rows = runs.rows(now_seconds);
    let has_version = model.record().is_some_and(|record| !record.versions.is_empty());
    let body = if !runs.loaded() {
        div()
    } else if rows.is_empty() {
        empty(model, has_version)
    } else {
        v_flex().flex_1().min_h_0().child(flow_run_header()).child(
            div()
                .id(FLOW_RUNS_LIST_ID)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows.iter().map(|row| {
                    flow_run_row(
                        row,
                        action_click(on_action, FlowAction::SelectExecution(row.id.clone())),
                    )
                })),
        )
    };
    div()
        .id(FLOW_RUNS_SELECTOR)
        .debug_selector(|| FLOW_RUNS_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(toolbar(model, on_action))
        .child(body)
}
