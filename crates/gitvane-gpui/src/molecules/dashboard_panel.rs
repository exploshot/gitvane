use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, SharedString, Window, div, px,
    relative, rgb,
};

use crate::atoms::{
    IconName, IconSize, SurfaceVariant, icon_sized, muted_text, pressable, surface,
};
use crate::model::{StatTile, StatTone};
use crate::theme;

pub fn panel_title(title: &'static str, extras: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(SharedString::from(title)),
        )
        .child(div().ml_auto().flex().items_center().gap_2().children(extras))
        .into_any_element()
}

pub fn collapsible_title(
    id: impl Into<ElementId>,
    title: &'static str,
    expanded: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let chevron = if expanded { IconName::ChevronDown } else { IconName::ChevronRight };
    pressable(
        div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(icon_sized(chevron, IconSize::Branch, theme::palette().text_muted))
            .child(
                div().text_sm().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title)),
            ),
        id,
        true,
        on_toggle,
    )
    .into_any_element()
}

pub fn panel(selector: &'static str, header: AnyElement, body: Option<AnyElement>) -> Div {
    let has_body = body.is_some();
    surface(SurfaceVariant::Standard)
        .debug_selector(move || selector.to_owned())
        .size_full()
        .child(
            div()
                .flex()
                .items_center()
                .flex_none()
                .h(px(theme::INSIGHTS_PANEL_TITLE_HEIGHT_PX))
                .px(px(theme::INSIGHTS_PANEL_PADDING_PX))
                .when(has_body, |header| {
                    header.border_b_1().border_color(rgb(theme::palette().panel_border))
                })
                .child(header),
        )
        .children(body.map(|body| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .p(px(theme::INSIGHTS_PANEL_PADDING_PX))
                .child(body)
        }))
}

pub fn quiet_line(text: &'static str) -> AnyElement {
    muted_text(text).into_any_element()
}

pub fn skeleton() -> AnyElement {
    div()
        .w_full()
        .h(px(theme::INSIGHTS_SKELETON_HEIGHT_PX))
        .rounded_md()
        .bg(rgb(theme::palette().surface_raised))
        .into_any_element()
}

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

pub fn stat_panel(selector: &'static str, tile: &StatTile) -> Div {
    let color = tone_color(tile.tone);
    panel(
        selector,
        panel_title(tile.label, Vec::new()),
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(theme::INSIGHTS_STAT_VALUE_PX))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::palette().text))
                        .child(SharedString::from(tile.value.clone())),
                )
                .child(sparkline(&tile.spark, color))
                .into_any_element(),
        ),
    )
}

pub fn dashboard_row(stacked: bool, items: Vec<(f32, AnyElement)>) -> Div {
    let filled: f32 = items.iter().map(|(span, _)| span).sum();
    let rest = theme::INSIGHTS_SPAN_FULL - filled;
    let filler = (!stacked && rest > 0.0).then(|| (rest, div().into_any_element()));
    div()
        .w_full()
        .flex()
        .gap(px(theme::INSIGHTS_GRID_GAP_PX))
        .when(stacked, |row| row.flex_col())
        .children(items.into_iter().chain(filler).map(|(span, item)| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .when(stacked, |cell| cell.w_full())
                .when(!stacked, |cell| {
                    cell.flex_basis(px((span - 1.0) * theme::INSIGHTS_GRID_GAP_PX)).flex_grow(span)
                })
                .child(item)
        }))
}
