use gpui::prelude::*;
use gpui::{Div, div, px};
use gpui_base::{h_flex, v_flex};
use gpui_component::scroll::Scrollable;

use crate::atoms::{ScrollRegion, meta_text, muted_text, progress_bar};
use crate::copy;
use crate::element_ids::{
    AGENT_METRICS_AGENT_SELECTOR, AGENT_METRICS_COST_SELECTOR, AGENT_METRICS_ISOLATION_SELECTOR,
    AGENT_METRICS_KIND_SELECTOR, AGENT_METRICS_RUN_SELECTOR, AGENT_METRICS_RUNS_SELECTOR,
    AGENT_METRICS_SELECTOR, AGENT_METRICS_SUCCESS_SELECTOR, AGENT_METRICS_THROUGHPUT_SELECTOR,
    AGENT_METRICS_TOKENS_SELECTOR, AGENT_METRICS_UNAVAILABLE_SELECTOR,
};
use crate::model::{
    MetricsReady, MetricsView, RunInspection, Share, ShareRow, StatsRow, TILE_LABELS,
};
use crate::molecules::{
    PanelHeader, PanelState, agent_no_repository, dashboard_panel, empty_state,
    inspector_field_row, stat_panel,
};
use crate::theme;

const TILE_SELECTORS: [&str; 4] = [
    AGENT_METRICS_RUNS_SELECTOR,
    AGENT_METRICS_SUCCESS_SELECTOR,
    AGENT_METRICS_TOKENS_SELECTOR,
    AGENT_METRICS_COST_SELECTOR,
];
const KIND_HEADERS: [&str; 6] = [
    copy::AGENT_METRICS_COLUMN_KIND,
    copy::AGENT_METRICS_RUNS,
    copy::AGENT_METRICS_SUCCESS,
    copy::AGENT_METRICS_COLUMN_DURATION,
    copy::AGENT_METRICS_TOKENS,
    copy::AGENT_METRICS_COST,
];
const AGENT_HEADERS: [&str; 6] = [
    copy::AGENT_METRICS_COLUMN_AGENT,
    copy::AGENT_METRICS_RUNS,
    copy::AGENT_METRICS_SUCCESS,
    copy::AGENT_METRICS_COLUMN_DURATION,
    copy::AGENT_METRICS_COLUMN_MERGED,
    copy::AGENT_METRICS_COLUMN_EDITED,
];

fn column_width(index: usize) -> f32 {
    if index == 0 {
        theme::AGENT_METRICS_KIND_COLUMN_PX
    } else {
        theme::AGENT_METRICS_NUMBER_COLUMN_PX
    }
}

fn cell(width: f32, text: impl IntoElement) -> Div {
    div().w(px(width)).flex_none().child(text)
}

fn stats_table(headers: [&'static str; 6], rows: &[StatsRow]) -> PanelState {
    if rows.is_empty() {
        return PanelState::Empty(copy::AGENT_METRICS_NO_KINDS);
    }
    let header = div().flex().children(
        headers
            .into_iter()
            .enumerate()
            .map(|(index, label)| cell(column_width(index), meta_text(label))),
    );
    let rows = rows.iter().map(|row| {
        div().flex().children(
            row.iter()
                .enumerate()
                .map(|(index, text)| cell(column_width(index), muted_text(text.clone()))),
        )
    });
    PanelState::Ready(v_flex().gap_1().child(header).children(rows).into_any_element())
}

fn share_row(day: &ShareRow) -> Div {
    h_flex()
        .gap_2()
        .child(cell(theme::AGENT_METRICS_DAY_COLUMN_PX, muted_text(day.label.clone())))
        .child(div().flex_1().child(match day.share {
            Share::Percent(percent) => progress_bar(percent),
            Share::Unmeasured => div(),
        }))
        .child(cell(theme::AGENT_METRICS_NUMBER_COLUMN_PX, muted_text(day.runs.to_string())))
}

fn share_list(rows: &[ShareRow]) -> PanelState {
    if rows.is_empty() {
        return PanelState::Empty(copy::AGENT_METRICS_NO_RUNS);
    }
    PanelState::Ready(v_flex().gap_1().children(rows.iter().map(share_row)).into_any_element())
}

fn panel_of(
    selector: &'static str,
    title: &'static str,
    range: Option<String>,
    state: PanelState,
) -> Div {
    dashboard_panel(selector, PanelHeader { title, range, extras: Vec::new() }, state)
}

fn tiles(view: Option<&MetricsReady>) -> Div {
    let range = copy::agent_metrics_window_range(theme::AGENT_METRICS_THROUGHPUT_DAYS);
    div().flex().gap_3().children(TILE_SELECTORS.into_iter().zip(TILE_LABELS).enumerate().map(
        |(index, (selector, label))| {
            let tile = view.and_then(|ready| ready.tiles.get(index));
            stat_panel(selector, label, tile, &range).flex_1()
        },
    ))
}

fn run_inspection(run: &RunInspection) -> Div {
    let rows =
        run.facts.iter().map(|(label, value)| inspector_field_row(label, value.clone(), None));
    let partial = run.partial.iter().cloned().map(muted_text);
    panel_of(
        AGENT_METRICS_RUN_SELECTOR,
        copy::AGENT_METRICS_SELECTED_RUN,
        Some(run.title.clone()),
        PanelState::Ready(v_flex().gap_1().children(rows).children(partial).into_any_element()),
    )
}

fn sections(view: Option<&MetricsReady>) -> Vec<Div> {
    let kinds = view.map_or(PanelState::Loading, |ready| stats_table(KIND_HEADERS, &ready.kinds));
    let agents =
        view.map_or(PanelState::Loading, |ready| stats_table(AGENT_HEADERS, &ready.agents));
    let days = view.map_or(PanelState::Loading, |ready| share_list(&ready.days));
    let isolation = view.map_or(PanelState::Loading, |ready| share_list(&ready.isolation));
    let mut sections = vec![
        tiles(view),
        panel_of(AGENT_METRICS_KIND_SELECTOR, copy::AGENT_METRICS_KINDS, None, kinds),
        panel_of(AGENT_METRICS_AGENT_SELECTOR, copy::AGENT_METRICS_AGENTS, None, agents),
        panel_of(
            AGENT_METRICS_THROUGHPUT_SELECTOR,
            copy::AGENT_METRICS_THROUGHPUT,
            Some(copy::agent_metrics_throughput_range(theme::AGENT_METRICS_THROUGHPUT_DAYS)),
            days,
        ),
        panel_of(AGENT_METRICS_ISOLATION_SELECTOR, copy::AGENT_METRICS_ISOLATION, None, isolation),
    ];
    sections.extend(view.and_then(|ready| ready.selected.as_ref()).map(run_inspection));
    sections
}

pub fn agent_metrics(view: &MetricsView) -> Scrollable<Div> {
    let sections = match view {
        MetricsView::Ready(ready) => sections(Some(ready)),
        MetricsView::Loading => sections(None),
        MetricsView::NoRepository => vec![agent_no_repository(
            workspace_runtime::agent_runs::AgentRunsUnavailableReason::NoRepository,
        )],
        MetricsView::Unavailable => vec![empty_state(
            copy::AGENT_METRICS_UNAVAILABLE,
            Some(copy::AGENT_METRICS_UNAVAILABLE_DETAIL),
            AGENT_METRICS_UNAVAILABLE_SELECTOR,
        )],
    };
    v_flex()
        .debug_selector(|| AGENT_METRICS_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .scroll_y(AGENT_METRICS_SELECTOR)
        .p_3()
        .gap_3()
        .children(sections)
}
