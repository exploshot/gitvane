use gpui::prelude::*;
use gpui::{AnyElement, Div, KeyDownEvent, MouseButton, ScrollHandle, px};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, SurfaceVariant, action_click, button,
    edit_action, icon_button, press, press_if, surface, text_input,
};
use crate::copy;
use crate::element_ids::{
    FLOW_AUTO_LAYOUT_ID, FLOW_REDO_ID, FLOW_TAB_DESIGNER_ID, FLOW_TAB_RUNS_ID,
    FLOW_TAB_SIMULATE_ID, FLOW_UNDO_ID, FLOW_WORKSPACE_EMPTY_SELECTOR, FLOW_WORKSPACE_SELECTOR,
    FLOW_YAML_APPLY_ID, FLOW_YAML_ID, FLOW_YAML_TOGGLE_ID, KEY_C, KEY_D, KEY_V, KEY_Z,
};
use crate::model::{CanvasView, FlowAction, FlowField, FlowLibraryModel, FlowTab};
use crate::molecules::{
    CentreTabView, centre_bar, centre_tab, empty_state, labeled_input, tab_track,
};
use crate::organisms::flow_designer::{FlowDesigner, flow_designer};
use crate::organisms::flow_forms::flow_forms;
use crate::organisms::flow_header::flow_header;
use crate::organisms::flow_palette::flow_palette;
use crate::organisms::flow_runs::flow_runs;
use crate::theme;
use gpui_base::{h_flex, v_flex};
use shared_types::flow::FlowSummary;

fn tabs(active: FlowTab, on_action: &ActionHandler<FlowAction>) -> AnyElement {
    let entries = [
        (FLOW_TAB_DESIGNER_ID, copy::FLOW_TAB_DESIGNER, FlowTab::Designer),
        (FLOW_TAB_RUNS_ID, copy::FLOW_TAB_RUNS, FlowTab::Runs),
        (FLOW_TAB_SIMULATE_ID, copy::FLOW_TAB_SIMULATE, FlowTab::Simulate),
    ];
    let views = entries
        .into_iter()
        .map(|(id, label, tab)| {
            centre_tab(
                &CentreTabView { id, label, count: None, tone: None, selected: tab == active },
                action_click(on_action, FlowAction::SelectTab(tab)),
            )
            .into_any_element()
        })
        .collect();
    centre_bar(vec![tab_track(views).into_any_element()], vec![]).into_any_element()
}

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

fn history_tools(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let history = |id: &'static str, glyph, label, enabled, action| {
        icon_button(
            id,
            glyph,
            label,
            IconButtonKind::Compact,
            press_if(enabled, action_click(on_action, action)),
        )
    };
    h_flex()
        .flex_none()
        .gap(px(theme::SPACE_8_PX))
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
        .child(history(
            FLOW_AUTO_LAYOUT_ID,
            IconName::ListTree,
            copy::FLOW_AUTO_LAYOUT,
            true,
            FlowAction::AutoLayout,
        ))
}

fn yaml_editor(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Div {
    let input = text_input(
        FLOW_YAML_ID,
        model.text(FlowField::Yaml),
        copy::FLOWS_IMPORT_TEXT_PLACEHOLDER,
        edit_action(on_action, |text| FlowAction::Edit(FlowField::Yaml, text)),
    )
    .multiline(theme::FLOW_YAML_HEIGHT_PX)
    .on_focus_action(on_action, FlowAction::Focus(FlowField::Yaml));
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(labeled_input(copy::FLOWS_IMPORT_TEXT_LABEL, input))
        .child(h_flex().child(button(
            ButtonKind::Primary,
            FLOW_YAML_APPLY_ID,
            copy::FLOW_YAML_APPLY,
            press(action_click(on_action, FlowAction::ApplyYaml)),
        )))
}

fn designer_body(
    model: &FlowLibraryModel,
    canvas: &CanvasView<'_>,
    designer: &FlowDesigner<'_>,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let editing_yaml = model.editing_yaml();
    let canvas_tools = (!editing_yaml).then(|| {
        let focus = designer.focus.clone();
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(theme::SPACE_8_PX))
            .child(flow_palette(on_action).flex_1().min_w_0())
            .child(history_tools(model, on_action))
            .on_mouse_up(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
    });
    let mode = if editing_yaml { copy::FLOW_YAML_HIDE } else { copy::FLOW_YAML_SHOW };
    let toolbar =
        h_flex().flex_none().justify_end().gap(px(theme::SPACE_8_PX)).children(canvas_tools).child(
            button(
                ButtonKind::Secondary,
                FLOW_YAML_TOGGLE_ID,
                mode,
                press(action_click(on_action, FlowAction::ToggleYaml)),
            ),
        );
    let body = v_flex().flex_1().min_h_0().gap_3().child(toolbar);
    if editing_yaml {
        return body.child(yaml_editor(model, on_action));
    }
    let handler = on_action.clone();
    body.child(flow_designer(designer, canvas, model, on_action)).on_key_down(
        move |event: &KeyDownEvent, _, cx| {
            let modifiers = &event.keystroke.modifiers;
            let key = event.keystroke.key.as_str();
            if let Some(action) = designer_key(key, modifiers.secondary(cx), modifiers.shift) {
                handler(action, cx);
                cx.stop_propagation();
            }
        },
    )
}

fn selected_body(
    model: &FlowLibraryModel,
    summary: &FlowSummary,
    now_seconds: i64,
    designer: &FlowDesigner<'_>,
    runs_scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Vec<AnyElement> {
    let tab = model.runs().tab();
    let body = match tab {
        FlowTab::Designer => model
            .canvas()
            .map(|canvas| designer_body(model, &canvas, designer, on_action).into_any_element()),
        FlowTab::Runs => Some(
            v_flex()
                .flex_1()
                .min_h_0()
                .gap_3()
                .child(flow_runs(model, now_seconds, runs_scroll, on_action))
                .children(
                    model.canvas().map(|canvas| flow_designer(designer, &canvas, model, on_action)),
                )
                .into_any_element(),
        ),
        FlowTab::Simulate => model
            .canvas()
            .map(|canvas| flow_designer(designer, &canvas, model, on_action).into_any_element()),
    };
    [
        Some(flow_header(summary, model, on_action).into_any_element()),
        Some(tabs(tab, on_action)),
        body,
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn flow_workspace(
    model: &FlowLibraryModel,
    now_seconds: i64,
    designer: &FlowDesigner<'_>,
    runs_scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let body = match model.selected() {
        Some(summary) => {
            selected_body(model, summary, now_seconds, designer, runs_scroll, on_action)
        }
        None => vec![
            empty_state(copy::FLOWS_SELECT_PROMPT, None, FLOW_WORKSPACE_EMPTY_SELECTOR)
                .into_any_element(),
        ],
    };
    surface(SurfaceVariant::Island)
        .debug_selector(|| FLOW_WORKSPACE_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .h_full()
        .gap_3()
        .p(px(theme::SPACE_16_PX))
        .children(flow_forms(model, on_action))
        .children(body)
}
