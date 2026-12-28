use gpui::prelude::*;
use gpui::{AnyElement, App, Div, FocusHandle, KeyDownEvent, SharedString, Window, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, ScrollRegion, action_click, button, edit_action, muted_text, press,
    secondary_button, section_title, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_DELETE_STEP_ID, FLOW_LABEL_ID, FLOW_PROVIDER_ID, FLOW_ROLE_ID, FLOW_STEP_BODY_ID,
    FLOW_STEP_CLOSE_ID, FLOW_STEP_DIALOG_SELECTOR, FLOW_STEP_EDIT_ID, FLOW_STEPPER_ATTEMPTS_KEY,
    FLOW_STEPPER_CONCURRENCY_KEY, FLOW_STEPPER_PARALLEL_KEY, FLOW_STEPPER_STEPS_KEY,
    flow_action_id,
};
use crate::model::{
    FlowAction, FlowField, FlowLibraryModel, FlowStepper, ReleaseField, agent_name, edge_target,
    stepper_state,
};
use crate::molecules::{
    SelectState, flow_stepper_row, inspector_field_row, labeled_input, select_row,
};
use crate::organisms::{ModalSections, ModalShell, modal_bar, modal_shell};
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType, FlowVersion};
use shared_types::release_flow::{FlowReleaseSettings, PromotionMode};
use workspace_runtime::flows::{FLOW_AGENT_CHOICES, FlowAgent};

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

const fn release_field(field: ReleaseField) -> (&'static str, &'static str) {
    match field {
        ReleaseField::Remote => ("flow-release-remote", copy::FLOW_RELEASE_REMOTE),
        ReleaseField::From => ("flow-release-from", copy::FLOW_RELEASE_FROM),
        ReleaseField::To => ("flow-release-to", copy::FLOW_RELEASE_TO),
        ReleaseField::Branch => ("flow-release-branch", copy::FLOW_RELEASE_BRANCH),
        ReleaseField::Command => ("flow-release-command", copy::FLOW_RELEASE_COMMAND),
        ReleaseField::Message => ("flow-release-message", copy::FLOW_RELEASE_MESSAGE),
        ReleaseField::Timeout => ("flow-release-timeout", copy::FLOW_RELEASE_TIMEOUT),
    }
}

fn release_fields(
    model: &FlowLibraryModel,
    release: &FlowReleaseSettings,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let fields =
        ReleaseField::ALL.into_iter().filter(|field| field.value(release).is_some()).map(|field| {
            let (id, label) = release_field(field);
            text_field(model, FlowField::Release(field), id, label, label, on_action)
        });
    let mode = match release {
        FlowReleaseSettings::Promote { mode, .. } => Some(match mode {
            PromotionMode::FastForwardOnly => copy::FLOW_RELEASE_FAST_FORWARD_ONLY,
            PromotionMode::MergeCommit => copy::FLOW_RELEASE_MERGE_COMMIT,
        }),
        _ => None,
    };
    v_flex().gap_3().children(fields).children(mode.map(|label| {
        button(
            ButtonKind::Secondary,
            "flow-release-mode",
            label,
            press(action_click(on_action, FlowAction::TogglePromotionMode)),
        )
    }))
}

pub fn flow_step_dialog(
    model: &FlowLibraryModel,
    focus: &FocusHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Option<AnyElement> {
    if !model.editing_step() {
        return None;
    }
    let step = model.step()?;
    let node = model.working()?.nodes.iter().find(|node| node.id == step)?;
    let release = node.settings.release.as_ref()?;
    let body = release_fields(model, release, on_action).p(px(theme::SPACE_16_PX));
    let footer = modal_bar().child(div().flex_1()).child(secondary_button(
        FLOW_STEP_CLOSE_ID,
        copy::FLOW_STEP_CLOSE,
        action_click(on_action, FlowAction::CloseStep),
    ));
    let shell = ModalShell {
        selector: FLOW_STEP_DIALOG_SELECTOR,
        width_px: theme::FORM_DIALOG_WIDTH_PX,
        height_px: theme::RELEASE_DIALOG_HEIGHT_PX,
        focus,
    };
    let sections = ModalSections {
        header: modal_bar().child(section_title(copy::FLOW_STEP_SETTINGS)),
        toolbar: div(),
        body: div().flex_1().min_h_0().child(body.scroll_y_fit(FLOW_STEP_BODY_ID)),
        footer,
    };
    let escape = on_action.clone();
    let close =
        move |_: &KeyDownEvent, _: &mut Window, cx: &mut App| escape(FlowAction::CloseStep, cx);
    Some(modal_shell(&shell, sections, close))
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
            h_flex()
                .justify_between()
                .gap_2()
                .type_primary()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(copy::flow_edge(&edge.outcome, target))),
                )
                .child(text_action(
                    flow_action_id(&format!("{}-{}", node.id, edge.outcome), DISCONNECT_ACTION),
                    copy::FLOW_INSPECTOR_DISCONNECT,
                    press(action_click(
                        on_action,
                        FlowAction::Disconnect {
                            from: edge.from.clone(),
                            outcome: edge.outcome.clone(),
                        },
                    )),
                ))
        })
        .collect();
    let empty = rows.is_empty().then(|| muted_text(copy::FLOW_INSPECTOR_EDGES_EMPTY));
    v_flex()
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
    let provider = match node.settings.provider.as_deref() {
        Some(provider) => agent_name(provider, model.accounts()),
        None => copy::FLOW_INSPECTOR_PROVIDER_NONE,
    };
    let provider_row = runs_agents.then(|| {
        let agents = FLOW_AGENT_CHOICES.iter().map(|agent| {
            (copy::flow_agent_label(agent).to_owned(), FlowAction::PickAgent((*agent).to_owned()))
        });
        let accounts = model.accounts().iter().map(|account| {
            let value = FlowAgent::account_value(&account.id);
            (account.name.clone(), FlowAction::PickAgent(value))
        });
        select_row(
            FLOW_PROVIDER_ID,
            copy::FLOW_INSPECTOR_PROVIDER,
            provider.to_owned(),
            SelectState { open: model.agent_menu(), enabled: true },
            FlowAction::SetAgentMenu,
            agents.chain(accounts).collect(),
            on_action,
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
    v_flex()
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
        .children(node.settings.release.as_ref().map(|_| {
            secondary_button(
                FLOW_STEP_EDIT_ID,
                copy::FLOW_EDIT_STEP,
                action_click(on_action, FlowAction::EditStep),
            )
        }))
        .children(steppers)
        .children(
            node.settings
                .workspace
                .clone()
                .map(|workspace| inspector_field_row(copy::FLOW_DETAIL_ISOLATION, workspace, None)),
        )
        .child(edges(definition, node, on_action))
        .child(button(
            ButtonKind::Danger,
            FLOW_DELETE_STEP_ID,
            copy::FLOW_DELETE_STEP,
            press(action_click(on_action, FlowAction::DeleteSelected)),
        ))
}

pub fn flow_versions_inspector(
    versions: &[FlowVersion],
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let rows = versions.iter().rev().map(|version| {
        let number = version.number;
        let key = number.to_string();
        let link = |label: &'static str, action: FlowAction| {
            text_action(flow_action_id(&key, label), label, press(action_click(on_action, action)))
        };
        v_flex()
            .gap_1()
            .child(muted_text(copy::flow_version_summary(
                number,
                version.definition.nodes.len(),
                version.definition.edges.len(),
            )))
            .child(
                h_flex()
                    .gap_3()
                    .child(link(copy::FLOW_VERSION_YAML, FlowAction::ViewVersionYaml(number)))
                    .child(link(copy::FLOW_VERSION_COPY, FlowAction::CopyVersion(number))),
            )
    });
    let empty = versions.is_empty().then(|| muted_text(copy::FLOW_VERSIONS_EMPTY));
    v_flex()
        .gap_2()
        .child(section_title(copy::flow_versions_title(versions.len())))
        .children(rows)
        .children(empty)
}

pub fn flow_limits_inspector(
    definition: &FlowDefinition,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    v_flex().gap_2().child(section_title(copy::FLOW_INSPECTOR_LIMITS_TITLE)).children(stepper_rows(
        definition,
        None,
        &[
            (FlowStepper::MaxParallel, copy::FLOW_DETAIL_MAX_PARALLEL, FLOW_STEPPER_PARALLEL_KEY),
            (FlowStepper::MaxSteps, copy::FLOW_DETAIL_MAX_STEPS, FLOW_STEPPER_STEPS_KEY),
        ],
        on_action,
    ))
}
