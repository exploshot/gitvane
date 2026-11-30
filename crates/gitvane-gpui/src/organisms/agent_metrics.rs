use gpui::prelude::*;
use gpui::{Div, div, px};
use gpui_base::v_flex;

use crate::atoms::{meta_text, muted_text, progress_bar};
use crate::copy;
use crate::element_ids::{
    AGENT_METRICS_COST_SELECTOR, AGENT_METRICS_KIND_SELECTOR, AGENT_METRICS_RUNS_SELECTOR,
    AGENT_METRICS_SELECTOR, AGENT_METRICS_SUCCESS_SELECTOR, AGENT_METRICS_THROUGHPUT_SELECTOR,
    AGENT_METRICS_TOKENS_SELECTOR, AGENT_METRICS_UNAVAILABLE_SELECTOR,
};
use crate::model::{DayRow, KindRow, MetricsReady, MetricsView};
use crate::molecules::{PanelHeader, PanelState, dashboard_panel, empty_state, stat_panel};
use crate::theme;

const TILE_SELECTORS: [&str; 4] = [
    AGENT_METRICS_RUNS_SELECTOR,
    AGENT_METRICS_SUCCESS_SELECTOR,
    AGENT_METRICS_TOKENS_SELECTOR,
    AGENT_METRICS_COST_SELECTOR,
];
const TILE_LABELS: [&str; 4] = [
    copy::AGENT_METRICS_RUNS,
    copy::AGENT_METRICS_SUCCESS,
    copy::AGENT_METRICS_TOKENS,
    copy::AGENT_METRICS_COST,
];

fn cell(text: String, width: f32) -> Div {
    div().w(px(width)).flex_none().child(muted_text(text))
}

fn head(text: &'static str, width: f32) -> Div {
    div().w(px(width)).flex_none().child(meta_text(text))
}

fn kind_table(kinds: &[KindRow]) -> PanelState {
    if kinds.is_empty() {
        return PanelState::Empty(copy::AGENT_METRICS_NO_KINDS);
    }
    let number = theme::AGENT_METRICS_NUMBER_COLUMN_PX;
    let header = div()
        .flex()
        .child(head(copy::AGENT_METRICS_COLUMN_KIND, theme::AGENT_METRICS_KIND_COLUMN_PX))
        .child(head(copy::AGENT_METRICS_COLUMN_RUNS, number))
        .child(head(copy::AGENT_METRICS_COLUMN_SUCCESS, number))
        .child(head(copy::AGENT_METRICS_COLUMN_DURATION, number))
        .child(head(copy::AGENT_METRICS_COLUMN_TOKENS, number))
        .child(head(copy::AGENT_METRICS_COLUMN_COST, number));
    let rows = kinds.iter().map(|row| {
        div()
            .flex()
            .child(cell(row.kind.to_owned(), theme::AGENT_METRICS_KIND_COLUMN_PX))
            .child(cell(row.runs.clone(), number))
            .child(cell(row.success.clone(), number))
            .child(cell(row.duration.clone(), number))
            .child(cell(row.tokens.clone(), number))
            .child(cell(row.cost.clone(), number))
    });
    PanelState::Ready(v_flex().gap_1().child(header).children(rows).into_any_element())
}

fn day_row(day: &DayRow) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(cell(day.label.clone(), theme::AGENT_METRICS_DAY_COLUMN_PX))
        .child(div().flex_1().children(day.percent.map(progress_bar)))
        .child(cell(day.runs.to_string(), theme::AGENT_METRICS_NUMBER_COLUMN_PX))
}

fn throughput(days: &[DayRow]) -> PanelState {
    if days.is_empty() {
        return PanelState::Empty(copy::AGENT_METRICS_NO_RUNS);
    }
    PanelState::Ready(v_flex().gap_1().children(days.iter().map(day_row)).into_any_element())
}

fn panel_of(selector: &'static str, title: &'static str, state: PanelState) -> Div {
    dashboard_panel(selector, PanelHeader { title, range: None, extras: Vec::new() }, state)
}

fn ready(view: &MetricsReady) -> Vec<Div> {
    let tiles = div().flex().gap_3().children(
        TILE_SELECTORS.iter().zip(TILE_LABELS).zip(&view.tiles).map(|((selector, label), tile)| {
            stat_panel(selector, label, Some(tile), copy::AGENT_METRICS_RANGE).flex_1()
        }),
    );
    vec![
        tiles,
        panel_of(AGENT_METRICS_KIND_SELECTOR, copy::AGENT_METRICS_KINDS, kind_table(&view.kinds)),
        panel_of(
            AGENT_METRICS_THROUGHPUT_SELECTOR,
            copy::AGENT_METRICS_THROUGHPUT,
            throughput(&view.days),
        ),
    ]
}

fn loading() -> Vec<Div> {
    let tiles = div().flex().gap_3().children(TILE_SELECTORS.iter().zip(TILE_LABELS).map(
        |(selector, label)| stat_panel(selector, label, None, copy::AGENT_METRICS_RANGE).flex_1(),
    ));
    vec![
        tiles,
        panel_of(AGENT_METRICS_KIND_SELECTOR, copy::AGENT_METRICS_KINDS, PanelState::Loading),
        panel_of(
            AGENT_METRICS_THROUGHPUT_SELECTOR,
            copy::AGENT_METRICS_THROUGHPUT,
            PanelState::Loading,
        ),
    ]
}

pub fn agent_metrics(view: &MetricsView) -> Div {
    let sections = match view {
        MetricsView::Ready(ready_view) => ready(ready_view),
        MetricsView::Loading => loading(),
        MetricsView::Unavailable => vec![empty_state(
            copy::AGENT_METRICS_UNAVAILABLE,
            Some(copy::AGENT_METRICS_UNAVAILABLE_DETAIL),
            AGENT_METRICS_UNAVAILABLE_SELECTOR,
        )],
    };
    v_flex()
        .id(AGENT_METRICS_SELECTOR)
        .debug_selector(|| AGENT_METRICS_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .children(sections)
}
