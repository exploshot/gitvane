use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::theme;

pub fn count_badge(count: impl Into<SharedString>) -> Div {
    toned_count_badge(count, theme::palette().text_muted)
}

pub fn toned_count_badge(count: impl Into<SharedString>, color: u32) -> Div {
    let palette = theme::palette();
    div()
        .flex_none()
        .px(px(theme::COUNT_BADGE_PADDING_X_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded_full()
        .bg(rgb(palette.surface_sunken))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::COUNT_BADGE_TEXT_PX))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(color))
        .child(count.into())
}
