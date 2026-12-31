use crate::symbols;
use gpui::prelude::*;
use gpui::{Div, ScrollHandle, SharedString, Stateful, div, px};
use shared_types::flow::{FlowExecution, FlowExecutionState};
use workspace_runtime::flow_execution::{FAILED_STEP_NOTE, resumable};
use workspace_runtime::release_service::pull_request_offer;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, StatusKind, action_click, action_press, action_press_if,
    button, muted_text, scrolled_rows, section_title, status_icon, text_action, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    CHECKS_FLOW_ID, FLOW_ALL_RUNS_ID, FLOW_DETAILS_ID, FLOW_RUNS_EMPTY_SELECTOR, FLOW_RUNS_LIST_ID,
    FLOW_RUNS_REFRESH_ID, FLOW_RUNS_RUN_ID, RELEASE_CONTINUE_ID, RELEASE_PULL_REQUEST_ID,
    RELEASE_RESOLVE_ID, flow_action_id, flow_decision_id, flow_run_filter_id,
};
use crate::messages::escape_control;
use crate::model::{
    DecisionRequest, FlowAction, FlowDecision, FlowLibraryModel, FlowWindow, ReleaseStartAction,
    RunFilter, allowed_flow_decisions, execution_run_links, execution_state_label, execution_tone,
    failure_reason, gate_reasons, lacks_checks, release_conflict, release_done_lines,
    review_answers, run_duration_label, run_events, run_position, run_started_label, run_verdict,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    empty_state, flow_run_header, flow_run_row, inspector_field_row, selectable_tab, timeline_row,
};
use crate::organisms::answer_body;
use crate::organisms::flow_designer::{FlowDesigner, flow_designer};
use crate::organisms::flow_steps::{section, side_column};
use crate::theme::{self, ThemeStyle};

fn run_button(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Stateful<Div> {
    let versioned = model.record().is_some_and(|record| !record.versions.is_empty());
    button(
        ButtonKind::Primary,
        FLOW_RUNS_RUN_ID,
        copy::FLOW_RUN,
        action_press_if(versioned && !model.dirty(), on_action, FlowAction::OpenRun),
    )
}

fn toolbar(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let active = model.runs().filter;
    let filters = RunFilter::EVERY.into_iter().map(|filter| {
        selectable_tab(
            flow_run_filter_id(filter.label()),
            filter.label(),
            filter == active,
            action_click(on_action, FlowAction::SetRunFilter(filter)),
        )
    });
    layout::inline(layout::NORMAL)
        .flex_none()
        .child(layout::inline(layout::COMPACT).children(filters))
        .child(div().flex_1())
        .child(button(
            ButtonKind::Ghost,
            FLOW_RUNS_REFRESH_ID,
            copy::FLOW_RUNS_REFRESH,
            action_press(on_action, FlowAction::RefreshRuns),
        ))
        .child(run_button(model, on_action))
}

fn table(
    model: &FlowLibraryModel,
    now_seconds: i64,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let runs = model.runs();
    let rows = runs.rows(now_seconds);
    let body = if !runs.loaded() {
        div()
    } else if rows.is_empty() {
        let line =
            if runs.count() == 0 { copy::FLOW_RUNS_EMPTY } else { copy::FLOW_RUNS_EMPTY_FILTERED };
        layout::column(layout::NORMAL)
            .items_center()
            .child(empty_state(line, None, FLOW_RUNS_EMPTY_SELECTOR))
            .children((runs.count() == 0).then(|| run_button(model, on_action)))
    } else {
        let height = theme::sized(theme::ROW_H_PX);
        let window = scrolled_rows(scroll, rows.len(), height);
        let shown = rows[window.clone()]
            .iter()
            .map(|row| {
                let select = action_click(on_action, FlowAction::SelectExecution(row.id.clone()));
                flow_run_row(row, select).into_any_element()
            })
            .collect();
        layout::column(px(0.0)).flex_1().min_h_0().child(flow_run_header()).child(virtual_list(
            FLOW_RUNS_LIST_ID,
            scroll,
            rows.len(),
            window,
            height,
            shown,
        ))
    };
    layout::column(layout::NORMAL).flex_1().min_h_0().child(toolbar(model, on_action)).child(body)
}

fn decision_button(
    execution: &FlowExecution,
    decision: FlowDecision,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    let kind = if decision.destructive() {
        ButtonKind::Danger
    } else if decision == FlowDecision::Resume {
        ButtonKind::Primary
    } else {
        ButtonKind::Secondary
    };
    let taken = FlowAction::DecideRun(DecisionRequest {
        execution_id: execution.id.clone(),
        revision: execution.revision,
        decision,
    });
    button(
        kind,
        flow_decision_id(&execution.id, decision),
        decision.label_in(execution.state),
        action_press(on_action, taken),
    )
}

fn release_actions(
    execution: &FlowExecution,
    on_action: &ActionHandler<FlowAction>,
) -> Vec<Stateful<Div>> {
    let stopped = execution.release.is_some()
        && matches!(
            execution.state,
            FlowExecutionState::Unavailable | FlowExecutionState::Interrupted
        );
    let taken = |kind, id: &'static str, label: &'static str, release| {
        button(kind, id, label, action_press(on_action, FlowAction::Release(release)))
    };
    let id = execution.id.clone();
    [
        release_conflict(execution).map(|_| {
            taken(
                ButtonKind::Primary,
                RELEASE_RESOLVE_ID,
                copy::RELEASE_RESOLVE.as_str(),
                ReleaseStartAction::OpenConflict(id.clone()),
            )
        }),
        stopped.then(|| {
            taken(
                ButtonKind::Secondary,
                RELEASE_CONTINUE_ID,
                copy::RELEASE_CONTINUE.as_str(),
                ReleaseStartAction::Continue(id.clone()),
            )
        }),
        pull_request_offer(execution).map(|_| {
            taken(
                ButtonKind::Secondary,
                RELEASE_PULL_REQUEST_ID,
                copy::RELEASE_OPEN_PULL_REQUEST.as_str(),
                ReleaseStartAction::OpenPullRequest(id.clone()),
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn bar(execution: &FlowExecution, on_action: &ActionHandler<FlowAction>) -> Div {
    let tone = execution_tone(execution.state);
    let state = [execution_state_label(execution).to_owned(), run_position(execution)]
        .join(symbols::DOT_SEPARATOR);
    let decisions = allowed_flow_decisions(execution)
        .into_iter()
        .filter(|decision| matches!(decision, FlowDecision::Resume | FlowDecision::Stop))
        .map(|decision| decision_button(execution, decision, on_action));
    layout::wrap(layout::NORMAL)
        .flex_none()
        .items_center()
        .child(button(
            ButtonKind::Ghost,
            FLOW_ALL_RUNS_ID,
            copy::FLOW_ALL_RUNS,
            action_press(on_action, FlowAction::AllRuns),
        ))
        .child(status_icon(StatusKind::of_tone(tone), tone.color()))
        .child(section_title(escape_control(&execution.package.title)))
        .child(muted_text(state))
        .child(div().flex_1())
        .children(release_actions(execution, on_action))
        .children(decisions)
        .child(button(
            ButtonKind::Secondary,
            FLOW_DETAILS_ID,
            copy::FLOW_DETAILS,
            action_press(on_action, FlowAction::ShowWindow(FlowWindow::Details)),
        ))
}

fn set_up_checks(
    execution: &FlowExecution,
    on_action: &ActionHandler<FlowAction>,
) -> Option<Stateful<Div>> {
    lacks_checks(execution).then(|| {
        button(
            ButtonKind::Primary,
            CHECKS_FLOW_ID,
            copy::CHECKS_SET_UP,
            action_press(
                on_action,
                FlowAction::SetUpChecks(execution.package.repository_path.clone()),
            ),
        )
    })
}

fn decision_card(execution: &FlowExecution, on_action: &ActionHandler<FlowAction>) -> Option<Div> {
    let decisions: Vec<FlowDecision> = allowed_flow_decisions(execution)
        .into_iter()
        .filter(|decision| matches!(decision, FlowDecision::Approve | FlowDecision::Reject))
        .collect();
    (!decisions.is_empty()).then(|| {
        section(copy::FLOW_YOUR_DECISION.as_str())
            .children(gate_reasons(execution).into_iter().map(muted_text))
            .child(
                layout::wrap(layout::NORMAL)
                    .children(set_up_checks(execution, on_action))
                    .children(
                        decisions
                            .into_iter()
                            .map(|taken| decision_button(execution, taken, on_action)),
                    ),
            )
            .children(
                run_verdict(execution).map(review_answers).into_iter().flatten().enumerate().map(
                    |(index, answer)| {
                        answer_body(&flow_action_id(&execution.id, &index.to_string()), &answer)
                    },
                ),
            )
    })
}

fn facts(execution: &FlowExecution, now_seconds: i64) -> Div {
    let fact = |label, value: String| inspector_field_row(label, value, None);
    section(copy::FLOW_RUN_FACTS.as_str())
        .child(fact(
            copy::FLOW_RUN_BRANCH_LABEL,
            escape_control(theme::branch_name(&execution.package.target_branch)),
        ))
        .child(fact(copy::FLOW_RUN_DETAIL_VERSION, execution.version.to_string()))
        .child(fact(
            copy::FLOW_RUN_DETAIL_STARTED,
            run_started_label(execution.created_at_ms, now_seconds),
        ))
        .child(fact(copy::FLOW_RUN_DETAIL_DURATION, run_duration_label(execution, now_seconds)))
}

fn events(execution: &FlowExecution) -> Div {
    section(copy::FLOW_RUN_EVENTS_TITLE.as_str()).children(run_events(execution).into_iter().map(
        |event| {
            let marker = status_icon(StatusKind::of_tone(event.tone), event.tone.color());
            let line = muted_text(event.text);
            let line = match event.tone {
                BadgeTone::Danger => line,
                _ => line.truncate(),
            };
            timeline_row(Some(event.at), marker, div().child(line))
        },
    ))
}

fn agent_runs(execution: &FlowExecution, on_action: &ActionHandler<FlowAction>) -> Option<Div> {
    let links = execution_run_links(execution);
    (!links.is_empty()).then(|| {
        section(copy::FLOW_AGENT_RUNS.as_str()).children(links.into_iter().map(|link| {
            let id = flow_action_id(&link.run_id, copy::FLOW_RUN_OPEN_AGENT.as_str());
            let open = action_press(on_action, FlowAction::OpenAgentRun(link.run_id));
            layout::inline(layout::NORMAL)
                .justify_between()
                .child(muted_text(link.label).min_w_0().truncate())
                .child(text_action(id, copy::FLOW_RUN_OPEN_AGENT.as_str(), open))
        }))
    })
}

fn run_view(
    model: &FlowLibraryModel,
    designer: &FlowDesigner<'_>,
    execution: &FlowExecution,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let done = release_done_lines(execution);
    let side = layout::column(layout::LOOSE)
        .children(
            failure_reason(execution)
                .map(|reason| div().type_primary().child(SharedString::from(reason))),
        )
        .children(
            (execution.state == FlowExecutionState::Unavailable && !resumable(execution))
                .then(|| muted_text(FAILED_STEP_NOTE)),
        )
        .children(decision_card(execution, on_action))
        .children((!done.is_empty()).then(|| {
            section(copy::RELEASE_STOP_DONE.as_str()).children(done.into_iter().map(muted_text))
        }))
        .child(facts(execution, now_seconds))
        .child(events(execution))
        .children(agent_runs(execution, on_action));
    let canvas = model.canvas().map(|canvas| flow_designer(designer, &canvas, model));
    layout::column(layout::NORMAL).flex_1().min_h_0().child(bar(execution, on_action)).child(
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(layout::column(px(0.0)).flex_1().min_w_0().min_h_0().children(canvas))
            .child(side_column(side)),
    )
}

pub(super) fn flow_runs(
    model: &FlowLibraryModel,
    designer: &FlowDesigner<'_>,
    now_seconds: i64,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    match model.runs().opened() {
        Some(execution) => run_view(model, designer, execution, now_seconds, on_action),
        None => table(model, now_seconds, scroll, on_action),
    }
}
