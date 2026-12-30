use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, ScrollHandle, div, px, rgb};
use gpui_component::input::InputState;
use shared_types::{AgentRun, AgentRunId};

use crate::atoms::{
    ActionHandler, ButtonKind, SurfaceVariant, action_click, action_press_if, button, caps_title,
    flow_list, flow_window, info_hint, input_field, meta_text, press_if, scroll_column,
    skeleton_line, spark_bars, surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_RUN_GROUP_PREFIX, AGENT_RUNS_LIST_ID, AGENT_RUNS_LIST_SELECTOR,
    AGENT_RUNS_NO_MATCHES_SELECTOR, AGENT_RUNS_RAIL_EMPTY_SELECTOR, AGENT_RUNS_SEARCH_ID,
    AGENT_USAGE_HINT_ID, AGENT_USAGE_MORE_ID,
};
use crate::model::{
    AgentRunAction, AgentRunsModel, AgentWindow, RowHeights, RunGroup, UsageView,
    run_started_label, usage_view,
};
use crate::molecules::{agent_run_row, empty_state, searched_empty_state, section_header};
use crate::theme;

const SKELETON_ROWS: usize = 4;
const SKELETON_WIDTH: f32 = 0.7;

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
    now_seconds: i64,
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
            run_started_label(run.updated_at_ms, now_seconds),
            selected == Some(run.run_id),
            repository_line(model, run),
            model.row_detail(run),
            action_click(on_action, AgentRunAction::Select(run.run_id)),
            press_if(
                model.waits_for_sign_in(run),
                action_click(on_action, AgentRunAction::AddSignIn),
            ),
        )
        .into_any_element(),
    }
}

fn repository_line(model: &AgentRunsModel, run: &AgentRun) -> Option<String> {
    let name = model.repository_label(run)?;
    Some(match model.folder_missing(run) {
        true => [name.as_str(), copy::AGENT_RUN_FOLDER_MISSING].join(copy::DOT_SEPARATOR),
        false => name,
    })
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
    now_seconds: i64,
    on_action: &ActionHandler<AgentRunAction>,
) -> AnyElement {
    if model.unavailable() {
        return static_body(Vec::new());
    }
    if !model.loaded() {
        return static_body(vec![skeleton().into_any_element()]);
    }
    if model.scope_is_empty() {
        return static_body(vec![
            empty_state(copy::AGENT_RUNS_EMPTY_TITLE, None, AGENT_RUNS_RAIL_EMPTY_SELECTOR)
                .px(px(theme::SPACE_14_PX))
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
        .map(|entry| entry_row(model, entry, selected, now_seconds, on_action))
        .collect();
    flow_list(AGENT_RUNS_LIST_ID, scroll, &heights, window, rows, None).into_any_element()
}

fn day_bars(usage: &UsageView) -> Div {
    let peak = usage.days.iter().map(|day| day.runs).fold(1, u64::max);
    let values: Vec<f32> = usage.days.iter().map(|day| day.runs as f32 / peak as f32).collect();
    let accent = theme::palette().accent;
    div().h(px(theme::AGENT_USAGE_BARS_HEIGHT_PX)).child(spark_bars(&values, accent, accent))
}

fn usage_footer(model: &AgentRunsModel, on_action: &ActionHandler<AgentRunAction>) -> Option<Div> {
    let usage = usage_view(model)?;
    let heading = layout::inline(layout::NORMAL)
        .child(caps_title(copy::AGENT_PAGE_USAGE))
        .child(info_hint(AGENT_USAGE_HINT_ID, copy::AGENT_PAGE_USAGE, copy::AGENT_PAGE_USAGE_ABOUT))
        .child(div().flex_1())
        .child(button(
            ButtonKind::Ghost,
            AGENT_USAGE_MORE_ID,
            copy::AGENT_PAGE_MORE,
            action_press_if(true, on_action, AgentRunAction::OpenWindow(AgentWindow::Usage)),
        ));
    let bars = (usage.runs >= theme::AGENT_USAGE_BARS_MIN_RUNS).then(|| day_bars(&usage));
    Some(
        layout::column(layout::COMPACT)
            .flex_none()
            .px(px(theme::SPACE_14_PX))
            .py(px(theme::SPACE_8_PX))
            .border_t_1()
            .border_color(rgb(theme::palette().border))
            .child(heading)
            .children(bars)
            .child(meta_text(usage.summary)),
    )
}

pub fn agent_run_list(
    model: &AgentRunsModel,
    scroll: &ScrollHandle,
    search: &Entity<InputState>,
    width_px: f32,
    now_seconds: i64,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    surface(SurfaceVariant::Island)
        .debug_selector(|| AGENT_RUNS_LIST_SELECTOR.to_owned())
        .flex_none()
        .h_full()
        .w(px(width_px))
        .child(
            div()
                .px(px(theme::SPACE_8_PX))
                .py_2()
                .child(input_field(search).id(AGENT_RUNS_SEARCH_ID)),
        )
        .child(gpui_base::v_flex().flex_1().min_h_0().child(body(
            model,
            scroll,
            now_seconds,
            on_action,
        )))
        .children(usage_footer(model, on_action))
}
