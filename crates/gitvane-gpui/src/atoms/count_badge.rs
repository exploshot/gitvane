use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use super::BadgeTone;
use crate::theme;

pub fn count_badge(count: impl Into<SharedString>) -> Div {
    toned_count_badge(count, None)
}

pub fn toned_count_badge(count: impl Into<SharedString>, tone: Option<BadgeTone>) -> Div {
    let palette = theme::palette();
    let badge = div()
        .flex_none()
        .px(px(theme::COUNT_BADGE_PADDING_X_PX))
        .border_1()
        .rounded_full()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::COUNT_BADGE_TEXT_PX))
        .font_weight(gpui::FontWeight::MEDIUM);
    let badge = match tone {
        Some(tone) => badge
            .border_color(gpui::transparent_black())
            .bg(theme::tint(tone.color(), theme::COUNT_BADGE_TONE_BG_PERCENT).rgba())
            .text_color(rgb(tone.color())),
        None => badge
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface_sunken))
            .text_color(rgb(palette.text_muted)),
    };
    badge.child(count.into())
}
