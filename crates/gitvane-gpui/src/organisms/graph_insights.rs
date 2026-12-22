use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Stateful, div, px, relative, rgb};

use shared_types::repository_insights::GraphHeatMetric;

use crate::atoms::ActionHandler;
use crate::copy;
use crate::element_ids::{GRAPH_INSIGHTS_CLEAR_ID, graph_heat_metric_id, graph_insight_bin_id};
use crate::model::{GRAPH_HEAT_CHOICES, GraphHeat, GraphInsights, bar_fraction};
use crate::molecules::{InsightsToggleAction, choice_segments};
use crate::theme;
use gpui_base::v_flex;

pub type BinPick = Rc<dyn Fn(usize, &mut App)>;
pub type InsightsClear = Rc<dyn Fn(&mut App)>;

pub struct GraphInsightsProps<'a> {
    pub state: &'a GraphInsights,
    pub on_toggle: &'a InsightsToggleAction,
    pub on_pick: &'a BinPick,
    pub on_clear: &'a InsightsClear,
    pub heat: &'a GraphHeat,
    pub on_metric: &'a ActionHandler<Option<GraphHeatMetric>>,
}

fn metric_label(metric: Option<GraphHeatMetric>) -> &'static str {
    match metric {
        None => copy::GRAPH_HEAT_OFF,
        Some(GraphHeatMetric::Churn) => copy::GRAPH_HEAT_CHURN,
        Some(GraphHeatMetric::FilesChanged) => copy::GRAPH_HEAT_FILES_CHANGED,
    }
}

fn metric_select(props: &GraphInsightsProps) -> Div {
    layout::inline(px(theme::SPACE_6_PX)).child(SharedString::from(copy::GRAPH_HEAT_OVERLAY)).child(
        choice_segments(
            GRAPH_HEAT_CHOICES,
            props.heat.metric(),
            graph_heat_metric_id,
            metric_label,
            |metric| metric,
            props.on_metric,
        ),
    )
}

fn bar(
    state: &GraphInsights,
    index: usize,
    count: u64,
    peak: u64,
    pick: &BinPick,
) -> Stateful<Div> {
    let colour =
        if state.marks(index) { theme::palette().accent } else { theme::palette().text_muted };
    let pick = Rc::clone(pick);
    div()
        .id(graph_insight_bin_id(index))
        .flex_1()
        .h_full()
        .flex()
        .items_end()
        .cursor_pointer()
        .on_click(move |_, _, cx| pick(index, cx))
        .child(div().w_full().h(relative(bar_fraction(count, peak))).bg(rgb(colour)))
}

fn clear_button(props: &GraphInsightsProps) -> Option<Stateful<Div>> {
    props.state.has_selection().then(|| {
        let clear = Rc::clone(props.on_clear);
        div()
            .id(GRAPH_INSIGHTS_CLEAR_ID)
            .cursor_pointer()
            .on_click(move |_, _, cx| clear(cx))
            .child(SharedString::from(copy::GRAPH_INSIGHTS_CLEAR))
    })
}

pub fn graph_insights(props: &GraphInsightsProps) -> Option<Div> {
    if !props.state.is_enabled() {
        return None;
    }
    let palette = theme::palette();
    let bars = props.state.map().into_iter().flat_map(|map| {
        let peak = map.bins.iter().fold(0, |peak, bin| peak.max(bin.count));
        map.bins
            .iter()
            .enumerate()
            .map(move |(index, bin)| bar(props.state, index, bin.count, peak, props.on_pick))
    });
    let status =
        props.state.is_empty_range().then(|| SharedString::from(copy::GRAPH_INSIGHTS_NONE));
    Some(
        v_flex()
            .flex_none()
            .h(px(theme::GRAPH_INSIGHTS_HEIGHT_PX))
            .px(px(theme::SPACE_8_PX))
            .bg(rgb(palette.panel_background))
            .border_b_1()
            .border_color(rgb(palette.panel_border))
            .text_size(px(theme::TYPE_CAPTION_PX))
            .text_color(rgb(palette.text_secondary))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_between()
                    .child(SharedString::from(copy::GRAPH_INSIGHTS_TITLE))
                    .child(metric_select(props))
                    .children(status)
                    .children(clear_button(props)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(theme::GRAPH_INSIGHTS_BAR_GAP_PX))
                    .children(bars),
            ),
    )
}
