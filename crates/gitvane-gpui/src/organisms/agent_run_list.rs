use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, ScrollHandle, SharedString, Stateful, div, px, rgb};
use gpui_component::input::InputState;
use shared_types::{AgentRun, AgentRunId};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, ScrollRegion, SurfaceVariant, action_click, flow_list,
    flow_window, icon_button, input_field, muted_text, press, pressable, scroll_column,
    skeleton_line, surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_OWNERSHIP_LIST_ID, AGENT_OWNERSHIP_PREFIX, AGENT_OWNERSHIP_ROW_PREFIX,
    AGENT_RUN_GROUP_PREFIX, AGENT_RUNS_LIST_ID, AGENT_RUNS_LIST_SELECTOR,
    AGENT_RUNS_NO_MATCHES_SELECTOR, AGENT_RUNS_RAIL_EMPTY_SELECTOR, AGENT_RUNS_SEARCH_ID,
    agent_run_control_id, prefixed_id,
};
use crate::model::{
    AgentRunAction, AgentRunsModel, MapWorktree, RowHeights, RunControl, RunGroup, Worktrees,
    run_controls, run_title,
};
use crate::molecules::{agent_run_row, empty_state, searched_empty_state, section_header};
use crate::theme;

const SKELETON_ROWS: usize = 4;
const SKELETON_WIDTH: f32 = 0.7;

fn control_icon(control: RunControl) -> IconName {
    match control {
        RunControl::Pause => IconName::Clock,
        RunControl::Resume => IconName::RefreshCw,
        RunControl::CheckInbox => IconName::MessageSquare,
        RunControl::Cancel => IconName::X,
        RunControl::RunAgain => IconName::RefreshCw,
        RunControl::Publish => IconName::GitPullRequest,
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

enum Entry<'a> {
    Header(RunGroup, usize),
    Run(&'a AgentRun),
}

fn entries<'a>(
    model: &AgentRunsModel,
    groups: Vec<(RunGroup, Vec<&'a AgentRun>)>,
) -> Vec<Entry<'a>> {
    groups
        .into_iter()
        .flat_map(|(group, runs)| {
            let shown = if model.is_folded(group) { Vec::new() } else { runs.clone() };
            std::iter::once(Entry::Header(group, runs.len()))
                .chain(shown.into_iter().map(Entry::Run))
        })
        .collect()
}

fn entry_lines(entry: &Entry) -> usize {
    match entry {
        Entry::Header(..) => theme::AGENT_RUN_HEADER_LINES,
        Entry::Run(_) => theme::AGENT_RUN_ROW_LINES,
    }
}

fn entry_row(
    model: &AgentRunsModel,
    entry: &Entry,
    selected: Option<AgentRunId>,
    on_action: &ActionHandler<AgentRunAction>,
) -> AnyElement {
    match entry {
        Entry::Header(group, count) => section_header(
            AGENT_RUN_GROUP_PREFIX,
            *group as usize,
            group.title(),
            Some(count.to_string().into()),
            !model.is_folded(*group),
            action_click(on_action, AgentRunAction::ToggleGroup(*group)),
            None,
        )
        .into_any_element(),
        Entry::Run(run) => agent_run_row(
            run,
            model.row_progress(run),
            selected == Some(run.run_id),
            row_controls(run, on_action),
            action_click(on_action, AgentRunAction::Select(run.run_id)),
        )
        .into_any_element(),
    }
}

fn skeleton() -> Div {
    layout::column(layout::LOOSE)
        .p(px(theme::SPACE_8_PX))
        .children((0..SKELETON_ROWS).map(|_| skeleton_line(SKELETON_WIDTH)))
}

fn static_body(rows: Vec<AnyElement>) -> AnyElement {
    scroll_column(AGENT_RUNS_LIST_ID).children(rows).into_any_element()
}

fn body(
    model: &AgentRunsModel,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<AgentRunAction>,
) -> AnyElement {
    if model.unavailable() {
        return static_body(Vec::new());
    }
    if !model.loaded() {
        return static_body(vec![skeleton().into_any_element()]);
    }
    if model.runs().is_empty() {
        return static_body(vec![
            empty_state(copy::AGENT_RUNS_EMPTY_TITLE, None, AGENT_RUNS_RAIL_EMPTY_SELECTOR)
                .into_any_element(),
        ]);
    }
    let groups = model.visible_groups();
    if groups.is_empty() {
        return static_body(vec![
            searched_empty_state(copy::AGENT_RUNS_NO_MATCHES, AGENT_RUNS_NO_MATCHES_SELECTOR)
                .into_any_element(),
        ]);
    }
    let selected = model.selected_run().map(|run| run.run_id);
    let entries = entries(model, groups);
    let heights = RowHeights::stacked(
        theme::sized(theme::AGENT_RUN_LINE_PX),
        entries.iter().map(entry_lines),
    );
    let window = flow_window(scroll, &heights);
    let rows = entries[window.clone()]
        .iter()
        .map(|entry| entry_row(model, entry, selected, on_action))
        .collect();
    flow_list(AGENT_RUNS_LIST_ID, scroll, &heights, window, rows, None).into_any_element()
}

fn owner_row(
    model: &AgentRunsModel,
    index: usize,
    owned: &MapWorktree,
    on_action: &ActionHandler<AgentRunAction>,
) -> AnyElement {
    let owner = owned.run_id.and_then(|run_id| model.run(run_id));
    let title = owner.map_or_else(|| copy::AGENT_OWNERSHIP_NO_OWNER.to_owned(), run_title);
    let state = owned.unavailable.then(|| copy::AGENT_MAP_WORKTREE_UNAVAILABLE.to_owned());
    let lines = [owned.path.clone(), title].into_iter().chain(state);
    let body = div()
        .px(px(theme::SPACE_8_PX))
        .py_1()
        .child(div().min_w_0().truncate().child(SharedString::from(owned.label.clone())))
        .children(lines.map(|line| div().min_w_0().truncate().child(muted_text(line))));
    match owner {
        Some(run) => pressable(
            body,
            prefixed_id(AGENT_OWNERSHIP_ROW_PREFIX, &index.to_string()),
            press(action_click(on_action, AgentRunAction::Select(run.run_id))),
        )
        .into_any_element(),
        None => body.into_any_element(),
    }
}

fn ownership(
    model: &AgentRunsModel,
    worktrees: &Worktrees,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let open = model.ownership_open();
    let count = match worktrees {
        Worktrees::Available(rows) => Some(rows.len().to_string().into()),
        Worktrees::Pending | Worktrees::Unavailable => None,
    };
    let header = section_header(
        AGENT_OWNERSHIP_PREFIX,
        0,
        copy::AGENT_OWNERSHIP_TITLE,
        count,
        open,
        action_click(on_action, AgentRunAction::ToggleOwnership),
        None,
    );
    let rows = match worktrees {
        _ if !open => Vec::new(),
        Worktrees::Pending => vec![skeleton().into_any_element()],
        Worktrees::Unavailable => {
            vec![muted_text(copy::AGENT_MAP_WORKTREE_UNAVAILABLE).into_any_element()]
        }
        Worktrees::Available(rows) if rows.is_empty() => {
            vec![muted_text(copy::AGENT_OWNERSHIP_EMPTY).into_any_element()]
        }
        Worktrees::Available(rows) => rows
            .iter()
            .enumerate()
            .map(|(index, owned)| owner_row(model, index, owned, on_action))
            .collect(),
    };
    gpui_base::v_flex()
        .flex_none()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(header)
        .child(
            div()
                .max_h(px(theme::AGENT_OWNERSHIP_MAX_HEIGHT_PX))
                .scroll_y(AGENT_OWNERSHIP_LIST_ID)
                .children(rows),
        )
}

pub fn agent_run_list(
    model: &AgentRunsModel,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<AgentRunAction>,
    search: &Entity<InputState>,
    width_px: f32,
    worktrees: &Worktrees,
) -> Div {
    surface(SurfaceVariant::Island)
        .debug_selector(|| AGENT_RUNS_LIST_SELECTOR.to_owned())
        .flex_none()
        .h_full()
        .w(px(width_px))
        .child(
            div()
                .px(px(theme::SPACE_8_PX))
                .pb_2()
                .child(input_field(search).id(AGENT_RUNS_SEARCH_ID)),
        )
        .child(
            gpui_base::v_flex()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(rgb(theme::palette().border))
                .child(body(model, scroll, on_action)),
        )
        .children((!model.unavailable()).then(|| ownership(model, worktrees, on_action)))
}
