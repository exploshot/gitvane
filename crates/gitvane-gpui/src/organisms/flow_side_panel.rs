use crate::messages::escape_control;
use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, badge, button, muted_text, press,
    secondary_button, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    FLOW_PANEL_SELECTOR, FLOW_PANEL_TOGGLE_ID, FLOW_RUNS_DETAILS_SELECTOR, FLOW_RUNS_REFRESH_ID,
    RELEASE_CONTINUE_ID, RELEASE_PULL_REQUEST_ID, RELEASE_RESOLVE_ID, flow_action_id,
    flow_decision_id, flow_run_step_id,
};
use crate::model::{
    DecisionRequest, FlowAction, FlowDecision, FlowDetailRow, FlowLibraryModel, FlowTab,
    ReleaseStartAction, allowed_flow_decisions, execution_detail_rows, execution_output_lines,
    execution_run_links, execution_state_label, execution_step_rows, execution_tone,
    flow_detail_rows, release_conflict,
};
use crate::molecules::{inspector_field_row, pickable_timeline_rows};
use crate::organisms::flow_simulation_panel::flow_simulation_panel;
use crate::organisms::{
    flow_limits_inspector, flow_step_inspector, flow_versions_inspector, side_panel,
};
use crate::theme;
use gpui_base::v_flex;
use shared_types::flow::{FlowExecution, FlowExecutionState};
use workspace_runtime::flow_execution::{FAILED_STEP_NOTE, resumable};
use workspace_runtime::release_service::pull_request_offer;

fn field_rows(rows: Vec<FlowDetailRow>) -> Div {
    layout::column(layout::NORMAL)
        .children(rows.into_iter().map(|row| inspector_field_row(row.label, row.value, None)))
}

fn run_links(execution: &FlowExecution, on_action: &ActionHandler<FlowAction>) -> Div {
    let rows = execution_run_links(execution).into_iter().map(|link| {
        layout::inline(layout::NORMAL)
            .justify_between()
            .child(muted_text(link.label).min_w_0().truncate())
            .child(text_action(
                flow_action_id(&link.run_id, copy::FLOW_RUN_OPEN_AGENT),
                copy::FLOW_RUN_OPEN_AGENT,
                press(action_click(on_action, FlowAction::OpenAgentRun(link.run_id))),
            ))
    });
    layout::column(layout::COMPACT).children(rows)
}

pub(crate) fn flow_decision_button(
    target: &str,
    execution: &FlowExecution,
    decision: FlowDecision,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    let action = FlowAction::DecideRun(DecisionRequest {
        execution_id: execution.id.clone(),
        revision: execution.revision,
        decision,
    });
    button(
        if decision.destructive() { ButtonKind::Danger } else { ButtonKind::Secondary },
        flow_decision_id(target, decision),
        decision.label(),
        press(action_click(on_action, action)),
    )
}

fn run_steps(
    execution: &FlowExecution,
    selected: Option<&str>,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let rows = execution_step_rows(execution, now_seconds);
    pickable_timeline_rows(&rows, on_action, |index| {
        let node = execution.nodes.get(index)?;
        let id = node.node_id.clone();
        let picked = selected == Some(id.as_str());
        Some((flow_run_step_id(&id), FlowAction::SelectStep(id), picked))
    })
}

fn release_actions(execution: &FlowExecution, on_action: &ActionHandler<FlowAction>) -> Div {
    let stopped = execution.release.is_some()
        && matches!(
            execution.state,
            FlowExecutionState::Unavailable | FlowExecutionState::Interrupted
        );
    let action = |id: &'static str, label: &'static str, release: ReleaseStartAction| {
        secondary_button(id, label, action_click(on_action, FlowAction::Release(release)))
    };
    let id = execution.id.clone();
    layout::wrap(layout::NORMAL)
        .children(stopped.then(|| {
            action(
                RELEASE_CONTINUE_ID,
                copy::RELEASE_CONTINUE,
                ReleaseStartAction::Continue(id.clone()),
            )
        }))
        .children(release_conflict(execution).map(|_| {
            action(
                RELEASE_RESOLVE_ID,
                copy::RELEASE_RESOLVE,
                ReleaseStartAction::OpenConflict(id.clone()),
            )
        }))
        .children(pull_request_offer(execution).map(|_| {
            action(
                RELEASE_PULL_REQUEST_ID,
                copy::RELEASE_OPEN_PULL_REQUEST,
                ReleaseStartAction::OpenPullRequest(id.clone()),
            )
        }))
}

fn run_body(
    execution: &FlowExecution,
    selected: Option<&str>,
    started_from: Option<String>,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let decisions = allowed_flow_decisions(execution)
        .into_iter()
        .map(|decision| flow_decision_button(&execution.id, execution, decision, on_action));
    v_flex()
        .debug_selector(|| FLOW_RUNS_DETAILS_SELECTOR.to_owned())
        .gap_3()
        .child(
            layout::inline(layout::NORMAL)
                .child(badge(
                    execution_state_label(execution.state),
                    execution_tone(execution.state),
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(escape_control(&execution.package.title))),
                ),
        )
        .children(started_from.map(muted_text))
        .child(field_rows(execution_detail_rows(execution, now_seconds)))
        .child(section_title(copy::FLOW_STEPS_TITLE))
        .child(run_steps(execution, selected, now_seconds, on_action))
        .child(run_links(execution, on_action))
        .children(
            (execution.state == FlowExecutionState::Unavailable && !resumable(execution))
                .then(|| muted_text(FAILED_STEP_NOTE)),
        )
        .child(release_actions(execution, on_action))
        .child(section_title(copy::FLOW_RUN_EVENTS_TITLE))
        .children(execution_output_lines(execution, now_seconds).into_iter().map(muted_text))
        .child(layout::wrap(layout::NORMAL).items_center().children(decisions).child(text_action(
            FLOW_RUNS_REFRESH_ID,
            copy::FLOW_RUNS_REFRESH,
            press(action_click(on_action, FlowAction::RefreshRuns)),
        )))
}

fn subject(
    model: &FlowLibraryModel,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Option<(&'static str, AnyElement)> {
    match model.runs().tab() {
        FlowTab::Runs => model.runs().selected().map(|execution| {
            (
                copy::FLOW_PANEL_RUN_TITLE,
                run_body(
                    execution,
                    model.canvas_step(),
                    model.runs().started_from(&execution.id),
                    now_seconds,
                    on_action,
                )
                .into_any_element(),
            )
        }),
        FlowTab::Simulate => model.working().map(|definition| {
            (
                copy::FLOW_PANEL_TRACE_TITLE,
                flow_simulation_panel(model, definition, on_action).into_any_element(),
            )
        }),
        FlowTab::Designer => {
            let record = model.record()?;
            let definition = model.working()?;
            let node = model
                .step()
                .and_then(|id| definition.nodes.iter().find(|candidate| candidate.id == id));
            let (title, body) = match node {
                Some(node) => (
                    copy::FLOW_PANEL_STEP_TITLE,
                    flow_step_inspector(model, definition, node, on_action),
                ),
                None => (
                    copy::FLOW_PANEL_FLOW_TITLE,
                    layout::column(layout::LOOSE)
                        .child(field_rows(flow_detail_rows(record, definition)))
                        .child(flow_limits_inspector(definition, on_action))
                        .child(flow_versions_inspector(&record.versions, on_action)),
                ),
            };
            Some((title, body.into_any_element()))
        }
    }
}

pub fn flow_side_panel(
    model: &FlowLibraryModel,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Option<Div> {
    let (title, body) = subject(model, now_seconds, on_action)?;
    let layout = model.panes().inspector();
    let toggle = text_action(
        FLOW_PANEL_TOGGLE_ID,
        if layout.is_collapsed() { copy::FLOW_PANEL_EXPAND } else { copy::FLOW_PANEL_COLLAPSE },
        press(action_click(on_action, FlowAction::ToggleInspector)),
    );
    let scrolled = div()
        .flex_1()
        .min_h_0()
        .scroll_y(FLOW_PANEL_SELECTOR)
        .p(px(theme::SPACE_16_PX))
        .child(body)
        .into_any_element();
    Some(
        side_panel(layout, title, toggle, scrolled)
            .debug_selector(|| FLOW_PANEL_SELECTOR.to_owned()),
    )
}
