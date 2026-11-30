use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, SharedString, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, SurfaceVariant, action_click, button, caps_title,
    input_field, meta_text, skeleton_line, surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_MODE_FLOWS_ID, AGENT_MODE_RUNS_ID, AGENT_RUN_GROUP_PREFIX, AGENT_RUNS_LIST_ID,
    AGENT_RUNS_LIST_SELECTOR, AGENT_RUNS_NEW_ID, AGENT_RUNS_NO_MATCHES_SELECTOR,
    AGENT_RUNS_RAIL_EMPTY_SELECTOR, AGENT_RUNS_SEARCH_ID, agent_run_control_id,
};
use crate::model::{AgentRunAction, AgentRunsModel, AgentsMode, RunControl, RunGroupView, RunRow};
use crate::molecules::{
    RunRowControl, agent_run_row, empty_state, searched_empty_state, section_header, selectable_tab,
};
use crate::theme;
use gpui_base::v_flex;

const SKELETON_ROWS: usize = 4;
const SKELETON_WIDTH: f32 = 0.7;

pub fn agent_mode_header(model: &AgentRunsModel, on_action: &ActionHandler<AgentRunAction>) -> Div {
    let mode = model.mode();
    let tab = |id: &'static str, target: AgentsMode| {
        selectable_tab(
            SharedString::from(id),
            target.label(),
            mode == target,
            action_click(on_action, AgentRunAction::SetMode(target)),
        )
    };
    v_flex()
        .flex_none()
        .gap_2()
        .p(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(caps_title(copy::AGENT_RUNS_TITLE))
                .child(meta_text(copy::agent_runs_active_count(model.active_count())))
                .child(div().flex_1())
                .children((mode == AgentsMode::Runs).then(|| {
                    button(
                        ButtonKind::Primary,
                        AGENT_RUNS_NEW_ID,
                        copy::AGENT_RUNS_NEW,
                        !model.unavailable(),
                        action_click(on_action, AgentRunAction::NewTask),
                    )
                })),
        )
        .children(model.usage_text().map(meta_text))
        .child(
            div()
                .flex()
                .gap_1()
                .child(tab(AGENT_MODE_RUNS_ID, AgentsMode::Runs))
                .child(tab(AGENT_MODE_FLOWS_ID, AgentsMode::Flows)),
        )
}

fn control_icon(control: RunControl) -> IconName {
    match control {
        RunControl::Pause => IconName::Clock,
        RunControl::Resume => IconName::RefreshCw,
        RunControl::CheckInbox => IconName::MessageSquare,
        RunControl::Cancel => IconName::X,
        RunControl::RunAgain => IconName::RefreshCw,
    }
}

fn row_controls(row: &RunRow, on_action: &ActionHandler<AgentRunAction>) -> Vec<RunRowControl> {
    row.controls
        .iter()
        .copied()
        .filter(|control| !control.destructive())
        .map(|control| RunRowControl {
            id: agent_run_control_id(&row.id, control),
            icon: control_icon(control),
            label: control.label(),
            on_click: Box::new(action_click(on_action, AgentRunAction::Control(row.id, control))),
        })
        .collect()
}

fn group_section(
    view: RunGroupView,
    on_action: &ActionHandler<AgentRunAction>,
) -> impl Iterator<Item = AnyElement> {
    let header = section_header(
        AGENT_RUN_GROUP_PREFIX,
        view.group as usize,
        view.title,
        view.rows.len().to_string(),
        !view.folded,
        action_click(on_action, AgentRunAction::ToggleGroup(view.group)),
        None,
    )
    .into_any_element();
    let rows = (!view.folded)
        .then(|| {
            view.rows
                .iter()
                .map(|row| {
                    agent_run_row(
                        row,
                        row_controls(row, on_action),
                        action_click(on_action, AgentRunAction::Select(row.id)),
                    )
                    .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .into_iter()
        .flatten();
    std::iter::once(header).chain(rows)
}

fn skeleton() -> Div {
    v_flex()
        .gap_3()
        .p(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
        .children((0..SKELETON_ROWS).map(|_| skeleton_line(SKELETON_WIDTH)))
}

fn body(
    model: &AgentRunsModel,
    now_seconds: i64,
    on_action: &ActionHandler<AgentRunAction>,
) -> Vec<AnyElement> {
    if model.unavailable() {
        return Vec::new();
    }
    if !model.loaded() {
        return vec![skeleton().into_any_element()];
    }
    if model.runs().is_empty() {
        return vec![
            empty_state(copy::AGENT_RUNS_EMPTY_TITLE, None, AGENT_RUNS_RAIL_EMPTY_SELECTOR)
                .into_any_element(),
        ];
    }
    let groups = model.visible_groups(now_seconds);
    if groups.is_empty() {
        return vec![
            searched_empty_state(copy::AGENT_RUNS_NO_MATCHES, AGENT_RUNS_NO_MATCHES_SELECTOR)
                .into_any_element(),
        ];
    }
    groups.into_iter().flat_map(|view| group_section(view, on_action)).collect()
}

pub fn agent_run_list(
    model: &AgentRunsModel,
    now_seconds: i64,
    on_action: &ActionHandler<AgentRunAction>,
    search: &Entity<InputState>,
    width_px: f32,
) -> Div {
    surface(SurfaceVariant::Island)
        .debug_selector(|| AGENT_RUNS_LIST_SELECTOR.to_owned())
        .flex_none()
        .h_full()
        .w(px(width_px))
        .child(agent_mode_header(model, on_action))
        .child(
            div()
                .px(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
                .pb_2()
                .child(input_field(search).id(AGENT_RUNS_SEARCH_ID)),
        )
        .child(
            div()
                .id(AGENT_RUNS_LIST_ID)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .border_t_1()
                .border_color(rgb(theme::palette().border))
                .children(body(model, now_seconds, on_action)),
        )
}
