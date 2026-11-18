use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, badge, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    FLOW_RUNS_DETAILS_SELECTOR, FLOW_RUNS_EMPTY_SELECTOR, FLOW_RUNS_LIST_ID,
    FLOW_RUNS_PROMPT_SELECTOR, FLOW_RUNS_REFRESH_ID, FLOW_RUNS_SELECTOR, flow_run_filter_id,
};
use crate::model::{
    FlowAction, FlowLibraryModel, RunFilter, execution_detail_rows, execution_event_lines,
    execution_state_label, execution_tone,
};
use crate::molecules::{empty_state, flow_execution_row, inspector_field_row, selectable_tab};
use crate::theme;
use shared_types::flow::FlowExecution;

fn toolbar(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let active = model.runs().filter();
    div()
        .flex()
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
        .child(action_button(
            FLOW_RUNS_REFRESH_ID,
            copy::FLOW_RUNS_REFRESH,
            true,
            action_click(on_action, FlowAction::RefreshRuns),
        ))
}

fn details(execution: &FlowExecution, now_seconds: i64) -> Div {
    div()
        .debug_selector(|| FLOW_RUNS_DETAILS_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(
                    execution_state_label(execution.state),
                    execution_tone(execution.state),
                ))
                .child(section_title(SharedString::from(execution.package.title.clone()))),
        )
        .child(
            div().flex().flex_col().gap_2().max_w(px(theme::FLOW_DETAILS_MAX_WIDTH_PX)).children(
                execution_detail_rows(execution, now_seconds)
                    .into_iter()
                    .map(|row| inspector_field_row(row.label, row.value, None)),
            ),
        )
        .child(section_title(copy::FLOW_RUN_EVENTS_TITLE))
        .children(execution_event_lines(execution, now_seconds).into_iter().map(muted_text))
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
        div().child(empty(model, has_version))
    } else {
        let list = div()
            .id(FLOW_RUNS_LIST_ID)
            .flex()
            .flex_col()
            .flex_none()
            .w(px(theme::FLOW_RUNS_LIST_WIDTH_PX))
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .children(rows.iter().map(|row| {
                flow_execution_row(
                    row,
                    action_click(on_action, FlowAction::SelectExecution(row.id.clone())),
                )
            }));
        let detail = match runs.selected() {
            Some(execution) => details(execution, now_seconds),
            None => div()
                .debug_selector(|| FLOW_RUNS_PROMPT_SELECTOR.to_owned())
                .flex_1()
                .text_color(rgb(theme::palette().text_muted))
                .child(copy::FLOW_RUNS_SELECT_PROMPT),
        };
        div().flex().flex_1().min_h_0().gap_3().child(list).child(detail)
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
