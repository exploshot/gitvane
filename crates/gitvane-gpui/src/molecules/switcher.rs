use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, IconName, IconSize, icon_sized, pressable, text_tooltip};
use crate::theme;

pub struct Segment {
    pub id: SharedString,
    pub label: &'static str,
    pub active: bool,
    pub enabled: bool,
    pub on_click: ClickHandler,
}

pub struct Switcher {
    pub id: SharedString,
    pub glyph: Option<IconName>,
    pub label: SharedString,
    pub tooltip: SharedString,
    pub accent: bool,
    pub enabled: bool,
    pub on_click: ClickHandler,
}

fn segment(segment: Segment) -> Stateful<Div> {
    let palette = theme::palette();
    let Segment { id, label, active, enabled, on_click } = segment;
    let selector = id.clone();
    pressable(
        div()
            .flex()
            .items_center()
            .h(px(theme::SEGMENT_HEIGHT_PX))
            .px(px(theme::SEGMENT_PADDING_X_PX))
            .rounded(px(theme::SEGMENT_RADIUS_PX))
            .text_sm()
            .child(label),
        id,
        enabled,
        on_click,
    )
    .debug_selector(move || selector.to_string())
    .when(active, |item| {
        item.bg(rgb(palette.accent_bg))
            .text_color(rgb(palette.accent))
            .font_weight(FontWeight::SEMIBOLD)
    })
    .when(!active, |item| item.text_color(rgb(palette.text_muted)))
    .when(enabled && !active, |item| {
        item.hover(|hover| hover.bg(rgb(palette.surface_raised)))
            .active(|pressed| pressed.bg(rgb(palette.accent_bg)))
    })
}

pub fn segmented_control(segments: Vec<Segment>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .p(px(theme::SEGMENT_TRACK_PADDING_PX))
        .rounded(px(theme::CONTROL_BUTTON_RADIUS_PX + theme::SEGMENT_TRACK_PADDING_PX))
        .border(px(theme::PANEL_BORDER_PX))
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().background))
        .children(segments.into_iter().map(segment))
}

pub fn switcher_button(switcher: Switcher) -> Stateful<Div> {
    let palette = theme::palette();
    let Switcher { id, glyph, label, tooltip, accent, enabled, on_click } = switcher;
    let selector = id.clone();
    let color = if accent { palette.teal } else { palette.text };
    pressable(
        div()
            .flex()
            .items_center()
            .gap(px(theme::CONTROL_BUTTON_GAP_PX))
            .h(px(theme::SEGMENT_HEIGHT_PX))
            .px(px(theme::CONTROL_BUTTON_PADDING_X_PX))
            .rounded(px(theme::CONTROL_BUTTON_RADIUS_PX))
            .text_sm()
            .text_color(rgb(color))
            .when(!accent, |item| item.font_weight(FontWeight::SEMIBOLD))
            .children(glyph.map(|glyph| icon_sized(glyph, IconSize::Branch, color)))
            .child(div().max_w(px(theme::SWITCHER_LABEL_MAX_WIDTH_PX)).truncate().child(label))
            .child(icon_sized(IconName::ChevronDown, IconSize::Chip, palette.text_muted)),
        id,
        enabled,
        on_click,
    )
    .debug_selector(move || selector.to_string())
    .tooltip(text_tooltip(tooltip))
    .when(enabled, |item| {
        item.hover(|hover| hover.bg(rgb(palette.surface_raised)))
            .active(|pressed| pressed.bg(rgb(palette.accent_bg)))
    })
}
