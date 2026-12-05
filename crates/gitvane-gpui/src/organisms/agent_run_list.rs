use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, Stateful, div, px, rgb};
use gpui_component::input::InputState;
use shared_types::{AgentRun, AgentRunId};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, SurfaceVariant, action_click, icon_button,
    input_field, press, skeleton_line, surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_RUN_GROUP_PREFIX, AGENT_RUNS_LIST_ID, AGENT_RUNS_LIST_SELECTOR,
    AGENT_RUNS_NO_MATCHES_SELECTOR, AGENT_RUNS_RAIL_EMPTY_SELECTOR, AGENT_RUNS_SEARCH_ID,
    agent_run_control_id,
};
use crate::model::{AgentRunAction, AgentRunsModel, RunControl, RunGroup, run_controls};
use crate::molecules::{agent_run_row, empty_state, searched_empty_state, section_header};
use crate::theme;
use gpui_base::v_flex;

const SKELETON_ROWS: usize = 4;
const SKELETON_WIDTH: f32 = 0.7;

fn control_icon(control: RunControl) -> IconName {
    match control {
        RunControl::Pause => IconName::Clock,
        RunControl::Resume => IconName::RefreshCw,
        RunControl::CheckInbox => IconName::MessageSquare,
        RunControl::Cancel => IconName::X,
        RunControl::RunAgain => IconName::RefreshCw,
    }
}

fn row_controls(run: &AgentRun, on_action: &ActionHandler<AgentRunAction>) -> Vec<Stateful<Div>> {
    let id = run.run_id;
    run_controls(run.state, run.kind)
        .into_iter()
        .filter(|control| !control.destructive())
        .map(|control| {
            icon_button(
                agent_run_control_id(&id, control),
                control_icon(control),
                control.label(),
                IconButtonKind::Compact,
                press(action_click(on_action, AgentRunAction::Control(id, control))),
            )
        })
        .collect()
}

fn group_section(
    model: &AgentRunsModel,
    (group, runs): (RunGroup, Vec<&AgentRun>),
    selected: Option<AgentRunId>,
    on_action: &ActionHandler<AgentRunAction>,
) -> Vec<AnyElement> {
    let folded = model.is_folded(group);
    let header = section_header(
        AGENT_RUN_GROUP_PREFIX,
        group as usize,
        group.title(),
        Some(runs.len().to_string().into()),
        !folded,
        action_click(on_action, AgentRunAction::ToggleGroup(group)),
        None,
    );
    let rows = runs.into_iter().filter(|_| !folded).map(|run| {
        agent_run_row(
            run,
            model.row_progress(run),
            selected == Some(run.run_id),
            row_controls(run, on_action),
            action_click(on_action, AgentRunAction::Select(run.run_id)),
        )
        .into_any_element()
    });
    std::iter::once(header.into_any_element()).chain(rows).collect()
}

fn skeleton() -> Div {
    v_flex()
        .gap_3()
        .p(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
        .children((0..SKELETON_ROWS).map(|_| skeleton_line(SKELETON_WIDTH)))
}

fn body(model: &AgentRunsModel, on_action: &ActionHandler<AgentRunAction>) -> Vec<AnyElement> {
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
    let groups = model.visible_groups();
    if groups.is_empty() {
        return vec![
            searched_empty_state(copy::AGENT_RUNS_NO_MATCHES, AGENT_RUNS_NO_MATCHES_SELECTOR)
                .into_any_element(),
        ];
    }
    let selected = model.selected_run().map(|run| run.run_id);
    groups.into_iter().flat_map(|group| group_section(model, group, selected, on_action)).collect()
}

pub fn agent_run_list(
    model: &AgentRunsModel,
    on_action: &ActionHandler<AgentRunAction>,
    search: &Entity<InputState>,
    width_px: f32,
) -> Div {
    surface(SurfaceVariant::Island)
        .debug_selector(|| AGENT_RUNS_LIST_SELECTOR.to_owned())
        .flex_none()
        .h_full()
        .w(px(width_px))
        .child(
            div()
                .px(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
                .pb_2()
                .child(input_field(search).id(AGENT_RUNS_SEARCH_ID)),
        )
        .child(
            v_flex()
                .id(AGENT_RUNS_LIST_ID)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .border_t_1()
                .border_color(rgb(theme::palette().border))
                .children(body(model, on_action)),
        )
}
