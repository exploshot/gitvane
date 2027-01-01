use gpui::prelude::*;
use gpui::{Div, KeyDownEvent, MouseButton, Stateful, div, px};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType};
use workspace_runtime::flows;

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, ScrollRegion, StatusKind, action_click,
    action_press, action_press_if, button, caps_title, icon_button, meta_text, muted_text, press,
    press_if, section_title, status_icon, text_action,
};
use crate::copy;
use crate::element_ids::{
    FLOW_ADD_STEP_ID, FLOW_AUTO_LAYOUT_ID, FLOW_DELETE_STEP_ID, FLOW_DUPLICATE_STEP_ID,
    FLOW_LIMITS_ID, FLOW_PANEL_SELECTOR, FLOW_REDO_ID, FLOW_STEP_BACK_ID, FLOW_STEP_EDIT_ID,
    FLOW_UNDO_ID, FLOW_YAML_TOGGLE_ID, KEY_C, KEY_D, KEY_V, KEY_Z, flow_action_id,
};
use crate::model::{FlowAction, FlowLibraryModel, FlowWindow, step_summary, wired_to};
use crate::molecules::content_layout as layout;
use crate::molecules::inspector_field_row;
use crate::organisms::flow_designer::{FlowDesigner, flow_designer};
use crate::theme;

fn designer_key(key: &str, secondary: bool, shift: bool) -> Option<FlowAction> {
    match (secondary, shift, key) {
        (true, false, KEY_Z) => Some(FlowAction::Undo),
        (true, true, KEY_Z) => Some(FlowAction::Redo),
        (true, false, KEY_C) => Some(FlowAction::CopyStep),
        (true, false, KEY_V) => Some(FlowAction::PasteStep),
        (true, false, KEY_D) => Some(FlowAction::DuplicateStep),
        _ => None,
    }
}

pub(super) fn side_column(body: Div) -> Div {
    div()
        .debug_selector(|| FLOW_PANEL_SELECTOR.to_owned())
        .flex_none()
        .w(px(theme::FLOW_SIDE_WIDTH_PX))
        .min_h_0()
        .child(body.scroll_y(FLOW_PANEL_SELECTOR))
}

pub(super) fn section(title: &str) -> Div {
    layout::column(layout::COMPACT).child(caps_title(title))
}

fn link(
    key: &str,
    label: &'static str,
    taken: FlowAction,
    on_action: &ActionHandler<FlowAction>,
) -> Stateful<Div> {
    text_action(flow_action_id(key, label), label, press(action_click(on_action, taken)))
}

fn tools(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let history = |id: &'static str, glyph, label, enabled, taken| {
        let handler = press_if(enabled, action_click(on_action, taken));
        icon_button(id, glyph, label, IconButtonKind::Compact, handler)
    };
    let text = |kind, id: &'static str, label: &'static str, taken| {
        button(kind, id, label, action_press(on_action, taken))
    };
    layout::inline(layout::NORMAL)
        .flex_none()
        .child(text(
            ButtonKind::Primary,
            FLOW_ADD_STEP_ID,
            copy::FLOW_PALETTE_TITLE.as_str(),
            FlowAction::ShowWindow(FlowWindow::AddStep),
        ))
        .child(history(
            FLOW_UNDO_ID,
            IconName::Undo2,
            copy::FLOW_UNDO,
            model.can_undo(),
            FlowAction::Undo,
        ))
        .child(history(
            FLOW_REDO_ID,
            IconName::Redo2,
            copy::FLOW_REDO,
            model.can_redo(),
            FlowAction::Redo,
        ))
        .child(text(
            ButtonKind::Secondary,
            FLOW_AUTO_LAYOUT_ID,
            copy::FLOW_AUTO_LAYOUT.as_str(),
            FlowAction::AutoLayout,
        ))
        .child(text(
            ButtonKind::Secondary,
            FLOW_YAML_TOGGLE_ID,
            copy::FLOW_YAML_SHOW.as_str(),
            FlowAction::ToggleYaml,
        ))
}

fn recent_runs(
    model: &FlowLibraryModel,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let recent = model.runs().recent(theme::FLOW_RECENT_RUNS, now_seconds);
    let empty =
        (recent.is_empty() && model.runs().loaded()).then(|| muted_text(copy::FLOW_NOT_RUN));
    section(copy::FLOW_RECENT_RUNS.as_str())
        .children(recent.into_iter().map(|run| {
            layout::inline(layout::NORMAL)
                .child(status_icon(StatusKind::of_tone(run.tone), run.tone.color()))
                .child(div().flex_1().min_w_0().truncate().child(link(
                    &run.id,
                    copy::FLOW_RUN_OPEN_AGENT.as_str(),
                    FlowAction::ShowRun(run.id.clone()),
                    on_action,
                )))
                .child(div().flex_1().min_w_0().truncate().child(muted_text(run.title)))
                .child(meta_text(run.started))
        }))
        .children(empty)
}

fn versions(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let saved = model.record().into_iter().flat_map(|record| record.versions.iter().rev());
    let rows = saved.map(|version| {
        let number = version.number;
        let key = number.to_string();
        layout::inline(layout::NORMAL)
            .flex_wrap()
            .justify_between()
            .child(muted_text(copy::flow_version_summary(number, version.definition.nodes.len())))
            .child(
                layout::inline(layout::NORMAL)
                    .flex_wrap()
                    .child(link(
                        &key,
                        copy::FLOW_VERSION_VIEW.as_str(),
                        FlowAction::ViewVersionYaml(number),
                        on_action,
                    ))
                    .child(link(
                        &key,
                        copy::FLOW_VERSION_COPY.as_str(),
                        FlowAction::UseVersion(number),
                        on_action,
                    )),
            )
    });
    let rows: Vec<Div> = rows.collect();
    let empty = rows.is_empty().then(|| muted_text(copy::FLOW_VERSIONS_EMPTY));
    section(copy::FLOW_SAVED_VERSIONS.as_str()).children(rows).children(empty)
}

fn outlook(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let problems = model.problems();
    if !problems.is_empty() {
        return section(copy::FLOW_TO_FIX.as_str()).children(problems.into_iter().enumerate().map(
            |(index, (node, sentence))| {
                let pick = action_press(on_action, FlowAction::SelectStep(node));
                text_action(
                    flow_action_id(&index.to_string(), copy::FLOW_TO_FIX.as_str()),
                    sentence,
                    pick,
                )
            },
        ));
    }
    let changes = model.changes();
    let Some(version) =
        model.record().map(|record| record.summary.latest_version).filter(|_| !changes.is_empty())
    else {
        return layout::column(layout::COMPACT);
    };
    section(&copy::flow_changed_since(version))
        .children(changes.iter().map(|change| muted_text(copy::flow_change(change))))
}

fn limits(definition: &FlowDefinition, on_action: &ActionHandler<FlowAction>) -> Div {
    let limits = &definition.limits;
    section(copy::FLOW_INSPECTOR_LIMITS_TITLE.as_str())
        .child(inspector_field_row(
            copy::FLOW_DETAIL_MAX_PARALLEL,
            limits.max_parallel_agents.to_string(),
            None,
        ))
        .child(inspector_field_row(
            copy::FLOW_DETAIL_MAX_STEPS,
            copy::flow_steps_limit(limits.max_steps),
            None,
        ))
        .child(button(
            ButtonKind::Secondary,
            FLOW_LIMITS_ID,
            copy::FLOW_CHANGE_LIMITS,
            action_press(on_action, FlowAction::ShowWindow(FlowWindow::Limits)),
        ))
}

fn connections(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    node: &FlowNode,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let editing = model.editing();
    let rows = flows::outcomes(node.kind).iter().map(|&outcome| {
        let target = wired_to(definition, &node.id, outcome);
        let key = format!("{}-{outcome}", node.id);
        let control = editing.then(|| match target {
            Some(_) => link(
                &key,
                copy::FLOW_INSPECTOR_DISCONNECT.as_str(),
                FlowAction::Disconnect { from: node.id.clone(), outcome: outcome.to_owned() },
                on_action,
            ),
            None => link(
                &key,
                copy::FLOW_CONNECT.as_str(),
                FlowAction::ShowWindow(FlowWindow::Connect(outcome)),
                on_action,
            ),
        });
        let name = target.map_or(copy::FLOW_NOT_CONNECTED.as_str(), |target| target.label.as_str());
        layout::inline(layout::NORMAL)
            .justify_between()
            .child(muted_text(copy::flow_edge(outcome, name)).min_w_0().truncate())
            .children(control)
    });
    section(copy::FLOW_NEXT_TITLE.as_str()).children(rows)
}

fn step(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    node: &FlowNode,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let settings = &node.settings;
    let fact =
        |label, value: Option<String>| value.map(|value| inspector_field_row(label, value, None));
    let problems = model.problems().into_iter().filter(|(id, _)| *id == node.id);
    let own = model.editing().then(|| {
        let copyable = node.kind != FlowNodeType::PackageReceived;
        layout::wrap(layout::NORMAL)
            .child(button(
                ButtonKind::Secondary,
                FLOW_STEP_EDIT_ID,
                copy::FLOW_EDIT_STEP,
                action_press(on_action, FlowAction::ShowWindow(FlowWindow::Settings)),
            ))
            .child(button(
                ButtonKind::Secondary,
                FLOW_DUPLICATE_STEP_ID,
                copy::FLOW_DUPLICATE,
                action_press_if(copyable, on_action, FlowAction::DuplicateStep),
            ))
            .children(copyable.then(|| {
                button(
                    ButtonKind::Danger,
                    FLOW_DELETE_STEP_ID,
                    copy::FLOW_DELETE_STEP,
                    action_press(on_action, FlowAction::DeleteSelected),
                )
            }))
    });
    layout::column(layout::LOOSE)
        .child(
            section(copy::FLOW_STEP.as_str())
                .child(section_title(copy::step_name(&node.id, &node.label)))
                .child(muted_text(step_summary(node, &model.accounts)))
                .children(fact(copy::FLOW_INSPECTOR_ROLE, settings.role.clone()))
                .children(fact(copy::FLOW_DETAIL_ISOLATION, settings.workspace.clone()))
                .children(fact(
                    copy::FLOW_DETAIL_ATTEMPTS,
                    settings.max_attempts.map(|tries| tries.to_string()),
                ))
                .children(problems.map(|(_, sentence)| {
                    div().text_color(gpui::rgb(theme::palette().danger)).child(sentence)
                })),
        )
        .child(connections(model, definition, node, on_action))
        .children(own)
        .child(button(
            ButtonKind::Ghost,
            FLOW_STEP_BACK_ID,
            copy::FLOW_STEP_BACK,
            action_press(on_action, FlowAction::Unselect),
        ))
}

fn side(
    model: &FlowLibraryModel,
    definition: &FlowDefinition,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let node =
        model.step().and_then(|id| definition.nodes.iter().find(|candidate| candidate.id == id));
    let body = match node {
        Some(node) => step(model, definition, node, on_action),
        None if model.editing() => layout::column(layout::LOOSE)
            .child(outlook(model, on_action))
            .child(limits(definition, on_action)),
        None => layout::column(layout::LOOSE).child(recent_runs(model, now_seconds, on_action)),
    };
    side_column(layout::column(layout::LOOSE).child(body).child(versions(model, on_action)))
}

pub(super) fn flow_steps(
    model: &FlowLibraryModel,
    designer: &FlowDesigner<'_>,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let body = div().flex().flex_1().min_h_0().gap_3();
    let (Some(canvas), Some(definition)) = (model.canvas(), model.working()) else {
        return body;
    };
    let editing = model.editing();
    let focus = designer.focus.clone();
    let handler = on_action.clone();
    let stage = layout::column(layout::NORMAL)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(flow_designer(designer, &canvas, model))
        .children(editing.then(|| {
            tools(model, on_action)
                .on_mouse_up(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
        }))
        .when(editing, |stage| {
            stage.on_key_down(move |event: &KeyDownEvent, _, cx| {
                let modifiers = &event.keystroke.modifiers;
                let key = event.keystroke.key.as_str();
                if let Some(taken) = designer_key(key, modifiers.secondary(cx), modifiers.shift) {
                    handler(taken, cx);
                    cx.stop_propagation();
                }
            })
        });
    body.child(stage).child(side(model, definition, now_seconds, on_action))
}
