use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::caps_title;
use crate::theme;
use gpui_base::v_flex;

pub fn side_card() -> Div {
    let palette = theme::palette();
    v_flex()
        .min_w_0()
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .bg(rgb(palette.surface))
}

pub fn callout() -> Div {
    let palette = theme::palette();
    v_flex()
        .gap_1()
        .px(px(theme::REVIEW_CALLOUT_PADDING_X_PX))
        .py(px(theme::REVIEW_CALLOUT_PADDING_Y_PX))
        .border_1()
        .border_color(palette.accent_bg.rgba())
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .bg(palette.accent_bg.rgba())
}

pub fn section_caption(title: &str, count: Option<usize>) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .gap(px(theme::SECTION_CAPTION_GAP_PX))
        .child(caps_title(title))
        .children(count.map(|count| {
            div()
                .flex_none()
                .px(px(theme::COUNT_BADGE_PADDING_X_PX))
                .border_1()
                .border_color(rgb(palette.border))
                .rounded(px(theme::COUNT_BADGE_RADIUS_PX))
                .bg(rgb(palette.background))
                .font_family(theme::MONO_FONT_FAMILY)
                .text_size(px(theme::COUNT_BADGE_TEXT_PX))
                .text_color(rgb(palette.text_muted))
                .child(SharedString::from(count.to_string()))
        }))
}

pub fn order_circle(order: u32) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::REVIEW_ORDER_CIRCLE_PX))
        .rounded_full()
        .bg(palette.accent_bg.rgba())
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::COUNT_BADGE_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.accent))
        .child(SharedString::from(order.to_string()))
}
