use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, badge, button, meta_text, muted_text, section_title,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    FLOW_PANEL_SELECTOR, FLOW_PANEL_TOGGLE_ID, FLOW_RUNS_DETAILS_SELECTOR, FLOW_RUNS_REFRESH_ID,
    flow_decision_id,
};
use crate::model::{
    FlowAction, FlowDetailRow, FlowLibraryModel, FlowTab, allowed_flow_decisions,
    execution_detail_rows, execution_output_lines, execution_state_label, execution_step_rows,
    execution_tone, flow_detail_rows,
};
use crate::molecules::inspector_field_row;
use crate::organisms::{flow_limits_inspector, flow_step_inspector, side_panel};
use crate::theme;
use shared_types::flow::FlowExecution;

fn field_rows(rows: Vec<FlowDetailRow>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(rows.into_iter().map(|row| inspector_field_row(row.label, row.value, None)))
}

fn run_body(
    execution: &FlowExecution,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let decisions = allowed_flow_decisions(execution.state).into_iter().map(|decision| {
        button(
            if decision.destructive() { ButtonKind::Danger } else { ButtonKind::Secondary },
            flow_decision_id(&execution.id, decision),
            decision.label(),
            true,
            action_click(on_action, FlowAction::Decide(decision)),
        )
    });
    let timeline = execution_step_rows(execution, now_seconds).into_iter().map(|step| {
        div()
            .flex()
            .items_center()
            .gap(px(theme::FLOW_TIMELINE_GAP_PX))
            .child(badge(step.state, step.tone))
            .child(div().flex_1().min_w_0().truncate().child(SharedString::from(step.label)))
            .children(step.duration.map(meta_text))
    });
    div()
        .debug_selector(|| FLOW_RUNS_DETAILS_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(
                    execution_state_label(execution.state),
                    execution_tone(execution.state),
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(execution.package.title.clone())),
                ),
        )
        .child(field_rows(execution_detail_rows(execution, now_seconds)))
        .child(section_title(copy::FLOW_STEPS_TITLE))
        .child(div().flex().flex_col().gap(px(theme::FLOW_TIMELINE_GAP_PX)).children(timeline))
        .child(section_title(copy::FLOW_RUN_EVENTS_TITLE))
        .children(execution_output_lines(execution, now_seconds).into_iter().map(muted_text))
        .child(div().flex().items_center().flex_wrap().gap_2().children(decisions).child(
            text_action(
                FLOW_RUNS_REFRESH_ID,
                copy::FLOW_RUNS_REFRESH,
                true,
                action_click(on_action, FlowAction::RefreshRuns),
            ),
        ))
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
                run_body(execution, now_seconds, on_action).into_any_element(),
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
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(field_rows(flow_detail_rows(record, definition)))
                        .child(flow_limits_inspector(definition, on_action)),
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
        true,
        action_click(on_action, FlowAction::ToggleInspector),
    );
    let scrolled = div()
        .id(FLOW_PANEL_SELECTOR)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(theme::PANEL_PADDING_X_PX))
        .child(body)
        .into_any_element();
    Some(
        side_panel(layout, title, toggle, scrolled)
            .debug_selector(|| FLOW_PANEL_SELECTOR.to_owned()),
    )
}
