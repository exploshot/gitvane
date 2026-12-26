use gpui::prelude::*;
use gpui::{Div, ScrollHandle, Stateful, div};

use crate::atoms::{ActionHandler, action_click, scrolled_rows, secondary_button, virtual_list};
use crate::copy;
use crate::element_ids::{
    FLOW_RUNS_EMPTY_SELECTOR, FLOW_RUNS_LIST_ID, FLOW_RUNS_REFRESH_ID, FLOW_RUNS_SELECTOR,
    flow_run_filter_id,
};
use crate::model::{FlowAction, FlowLibraryModel, RunFilter};
use crate::molecules::{empty_state, flow_run_header, flow_run_row, selectable_tab};
use crate::theme;
use gpui_base::{h_flex, v_flex};

fn toolbar(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let active = model.runs().filter();
    h_flex()
        .flex_none()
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
        .child(secondary_button(
            FLOW_RUNS_REFRESH_ID,
            copy::FLOW_RUNS_REFRESH,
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
    scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    let runs = model.runs();
    let visible = runs.visible();
    let has_version = model.record().is_some_and(|record| !record.versions.is_empty());
    let body = if !runs.loaded() {
        div()
    } else if visible.is_empty() {
        empty(model, has_version)
    } else {
        let window = scrolled_rows(scroll, visible.len(), theme::sized(theme::ROW_H_PX));
        let rows = visible[window.clone()]
            .iter()
            .map(|execution| {
                let row = runs.row_of(execution, now_seconds);
                let select = action_click(on_action, FlowAction::SelectExecution(row.id.clone()));
                flow_run_row(&row, select).into_any_element()
            })
            .collect();
        v_flex().flex_1().min_h_0().child(flow_run_header()).child(virtual_list(
            FLOW_RUNS_LIST_ID,
            scroll,
            visible.len(),
            window,
            theme::sized(theme::ROW_H_PX),
            rows,
        ))
    };
    v_flex()
        .id(FLOW_RUNS_SELECTOR)
        .debug_selector(|| FLOW_RUNS_SELECTOR.to_owned())
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(toolbar(model, on_action))
        .child(body)
}
