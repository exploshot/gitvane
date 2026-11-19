use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, relative, rgb};

use super::dashboard_panel::{PanelHeader, PanelState, dashboard_panel};
use crate::atoms::skeleton_line;
use crate::model::{StatTile, StatTone};
use crate::theme;

fn tone_color(tone: StatTone) -> u32 {
    match tone {
        StatTone::Neutral => theme::palette().accent,
        StatTone::Positive => theme::palette().success,
        StatTone::Negative => theme::palette().danger,
    }
}

fn sparkline(values: &[f32], color: u32) -> Div {
    div().flex().items_end().gap(px(theme::INSIGHTS_SPARK_GAP_PX)).size_full().children(
        values.iter().map(|value| {
            div()
                .flex_1()
                .min_w_0()
                .h(relative(*value))
                .min_h(px(theme::INSIGHTS_SPARK_MIN_PX))
                .rounded_sm()
                .bg(rgb(color))
                .opacity(if *value > 0.0 { 1.0 } else { theme::INSIGHTS_SPARK_ZERO_OPACITY })
        }),
    )
}

fn stat_value(value: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::INSIGHTS_STAT_VALUE_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme::palette().text))
        .child(value.into())
}

fn stat_row(value: Div, spark: Div) -> Div {
    div().flex().items_center().gap_3().child(div().flex_1().min_w_0().child(value)).child(
        div()
            .flex_none()
            .w(px(theme::INSIGHTS_STAT_SPARK_WIDTH_PX))
            .h(px(theme::INSIGHTS_SPARK_HEIGHT_PX))
            .child(spark),
    )
}

fn stat_tile(tile: &StatTile) -> Div {
    stat_row(stat_value(tile.value.clone()), sparkline(&tile.spark, tone_color(tile.tone)))
}

fn stat_tile_skeleton() -> Div {
    stat_row(
        skeleton_line(theme::INSIGHTS_STAT_SKELETON_WIDTH),
        div().size_full().rounded_sm().bg(rgb(theme::palette().border)),
    )
}

pub fn stat_panel(
    selector: &'static str,
    label: &'static str,
    tile: Option<&StatTile>,
    range: &str,
) -> Div {
    let body = tile.map_or_else(stat_tile_skeleton, stat_tile);
    dashboard_panel(
        selector,
        PanelHeader { title: label, range: Some(range.to_owned()), extras: Vec::new() },
        PanelState::Ready(body.into_any_element()),
    )
}
