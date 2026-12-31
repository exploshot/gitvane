use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};
use texts::Caption;

use super::dashboard_panel::{PanelHeader, PanelState, dashboard_panel};
use crate::atoms::{skeleton_line, spark_bars};
use crate::model::{StatTile, StatTone};
use crate::theme::{self, ThemeStyle};

fn tone_color(tone: StatTone) -> u32 {
    match tone {
        StatTone::Neutral => theme::palette().accent,
        StatTone::Positive => theme::palette().success,
        StatTone::Negative => theme::palette().danger,
    }
}

fn stat_value(value: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::sized(theme::TYPE_STAT_PX)))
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
    stat_row(
        stat_value(tile.value.clone()),
        spark_bars(&tile.spark, tone_color(tile.tone), tone_color(tile.tone)),
    )
}

fn stat_tile_skeleton() -> Div {
    stat_row(
        skeleton_line(theme::INSIGHTS_STAT_SKELETON_WIDTH),
        div().size_full().radius_sm().bg(rgb(theme::palette().border)),
    )
}

pub fn stat_panel(
    selector: &'static str,
    label: impl Into<Caption>,
    tile: Option<&StatTile>,
    range: &str,
) -> Div {
    let body = tile.map_or_else(stat_tile_skeleton, stat_tile);
    dashboard_panel(
        selector,
        PanelHeader { title: label.into(), range: Some(range.to_owned()), extras: Vec::new() },
        PanelState::Ready(body.into_any_element()),
    )
}
