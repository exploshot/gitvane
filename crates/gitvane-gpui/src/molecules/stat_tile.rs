use gpui::prelude::*;
use gpui::{AnyElement, Div, FontWeight, SharedString, div, px, relative, rgb};

use super::dashboard_panel::{PanelHeader, PanelState, dashboard_panel};
use crate::atoms::{muted_text, skeleton_line};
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
    div()
        .flex()
        .items_end()
        .gap(px(theme::INSIGHTS_SPARK_GAP_PX))
        .w_full()
        .h(px(theme::INSIGHTS_SPARK_HEIGHT_PX))
        .children(values.iter().map(|value| {
            div()
                .flex_1()
                .min_w_0()
                .h(relative(*value))
                .min_h(px(theme::INSIGHTS_SPARK_MIN_PX))
                .rounded_sm()
                .bg(rgb(color))
                .opacity(if *value > 0.0 { 1.0 } else { theme::INSIGHTS_SPARK_ZERO_OPACITY })
        }))
}

fn stat_value(value: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(theme::INSIGHTS_STAT_VALUE_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(value.into())
}

pub fn stat_tile(tile: &StatTile) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(stat_value(tile.value.clone(), theme::palette().text))
        .child(sparkline(&tile.spark, tone_color(tile.tone)))
        .into_any_element()
}

pub fn stat_card(label: &'static str, value: impl Into<SharedString>, color: u32) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(theme::AGENT_METRIC_TILE_MIN_PX))
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .child(stat_value(value, color))
        .child(muted_text(label))
}

fn stat_tile_skeleton() -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .h(px(theme::INSIGHTS_STAT_VALUE_PX))
                .child(skeleton_line(theme::INSIGHTS_STAT_SKELETON_WIDTH)),
        )
        .child(
            div()
                .w_full()
                .h(px(theme::INSIGHTS_SPARK_HEIGHT_PX))
                .rounded_sm()
                .bg(rgb(theme::palette().border)),
        )
        .into_any_element()
}

pub fn stat_pending_panel(selector: &'static str, label: &'static str, range: &str) -> Div {
    dashboard_panel(
        selector,
        PanelHeader { title: label, range: Some(range.to_owned()), extras: Vec::new() },
        PanelState::Pending(stat_tile_skeleton()),
    )
}

pub fn stat_panel(selector: &'static str, tile: &StatTile, range: &str) -> Div {
    dashboard_panel(
        selector,
        PanelHeader { title: tile.label, range: Some(range.to_owned()), extras: Vec::new() },
        PanelState::Ready(stat_tile(tile)),
    )
}
