use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, section_title,
    text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_DELETE_STEP_ID, FLOW_LABEL_ID, FLOW_PROVIDER_ID, FLOW_ROLE_ID, FLOW_STEPPER_ATTEMPTS_KEY,
    FLOW_STEPPER_CONCURRENCY_KEY, FLOW_STEPPER_PARALLEL_KEY, FLOW_STEPPER_STEPS_KEY,
    flow_action_id,
};
use crate::model::{
    FlowAction, FlowField, FlowLibraryModel, FlowStepper, edge_target, stepper_state,
};
use crate::molecules::{flow_stepper_row, inspector_field_row, labeled_input};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType};

const DISCONNECT_ACTION: &str = "disconnect";

fn text_field(
    model: &FlowLibraryModel,
    field: FlowField,
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    labeled_input(
        label,
        text_input(
            id,
            model.text(field),
            placeholder,
            edit_action(on_action, move |text| FlowAction::Edit(field, text)),
        )
        .on_focus_action(on_action, FlowAction::Focus(field)),
    )
}

fn stepper_rows(
    definition: &FlowDefinition,
    node: Option<&FlowNode>,
    entries: &[(FlowStepper, &'static str, &'static str)],
    on_action: &ActionHandler<FlowAction>,
) -> Vec<Div> {
    entries
        .iter()
        .copied()
        .filter_map(|(stepper, label, key)| {
            let state = stepper_state(stepper, definition, node)?;
            Some(flow_stepper_row(label, key, stepper, state, on_action))
        })
        .collect()
}

fn edges(
    definition: &FlowDefinition,
    node: &FlowNode,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let rows: Vec<Div> = definition
        .edges
        .iter()
        .filter(|edge| edge.from == node.id)
        .map(|edge| {
            let target = match edge_target(definition, edge) {
                Some(target) => target.label.as_str(),
                None => copy::FLOW_EDGE_MISSING_TARGET,
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(copy::flow_edge(&edge.outcome, target))),
                )
                .child(text_action(
                    flow_action_id(&format!("{}-{}", node.id, edge.outcome), DISCONNECT_ACTION),
                    copy::FLOW_INSPECTOR_DISCONNECT,
                    true,
                    action_click(
                        on_action,
                        FlowAction::Disconnect {
                            from: edge.from.clone(),
                            outcome: edge.outcome.clone(),
                        },
                    ),
                ))
        })
        .collect();
    let empty = rows.is_empty().then(|| muted_text(copy::FLOW_INSPECTOR_EDGES_EMPTY));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::FLOW_INSPECTOR_EDGES_TITLE))
        .children(rows)
        .children(empty)
}

pub fn flow_step_inspector(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    node: &FlowNode,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let runs_agents = node.kind == FlowNodeType::AgentsRun;
    let provider = match node.settings.provider.clone() {
        Some(provider) => SharedString::from(provider),
        None => SharedString::from(copy::FLOW_INSPECTOR_PROVIDER_NONE),
    };
    let provider_row = runs_agents.then(|| {
        inspector_field_row(
            copy::FLOW_INSPECTOR_PROVIDER,
            provider,
            Some(text_action(
                FLOW_PROVIDER_ID,
                copy::FLOW_INSPECTOR_PROVIDER_CHANGE,
                true,
                action_click(on_action, FlowAction::CycleProvider),
            )),
        )
    });
    let role_field = runs_agents.then(|| {
        text_field(
            model,
            FlowField::NodeRole,
            FLOW_ROLE_ID,
            copy::FLOW_INSPECTOR_ROLE,
            copy::FLOW_INSPECTOR_ROLE_PLACEHOLDER,
            on_action,
        )
    });
    let steppers = stepper_rows(
        definition,
        Some(node),
        &[
            (FlowStepper::Concurrency, copy::FLOW_DETAIL_CONCURRENCY, FLOW_STEPPER_CONCURRENCY_KEY),
            (FlowStepper::Attempts, copy::FLOW_DETAIL_ATTEMPTS, FLOW_STEPPER_ATTEMPTS_KEY),
        ],
        on_action,
    );
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(text_field(
            model,
            FlowField::NodeLabel,
            FLOW_LABEL_ID,
            copy::FLOW_INSPECTOR_LABEL,
            copy::FLOW_INSPECTOR_LABEL_PLACEHOLDER,
            on_action,
        ))
        .children(role_field)
        .children(provider_row)
        .children(steppers)
        .child(edges(definition, node, on_action))
        .child(button(
            ButtonKind::Danger,
            FLOW_DELETE_STEP_ID,
            copy::FLOW_DELETE_STEP,
            true,
            action_click(on_action, FlowAction::DeleteSelected),
        ))
}

pub fn flow_limits_inspector(
    definition: &FlowDefinition,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(section_title(copy::FLOW_INSPECTOR_LIMITS_TITLE))
        .children(stepper_rows(
            definition,
            None,
            &[
                (
                    FlowStepper::MaxParallel,
                    copy::FLOW_DETAIL_MAX_PARALLEL,
                    FLOW_STEPPER_PARALLEL_KEY,
                ),
                (FlowStepper::MaxSteps, copy::FLOW_DETAIL_MAX_STEPS, FLOW_STEPPER_STEPS_KEY),
            ],
            on_action,
        ))
}
