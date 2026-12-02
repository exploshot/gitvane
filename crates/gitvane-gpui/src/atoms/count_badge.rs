use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use super::BadgeTone;
use crate::theme;

#[derive(Clone, Copy)]
pub enum CountStyle {
    Plain,
    Pill,
    Tone(BadgeTone),
}

pub fn count_badge(count: impl Into<SharedString>) -> Div {
    count_pill(count, CountStyle::Plain)
}

pub fn count_pill(count: impl Into<SharedString>, style: CountStyle) -> Div {
    let palette = theme::palette();
    let badge = div()
        .flex_none()
        .px(px(theme::COUNT_BADGE_PADDING_X_PX))
        .text_size(px(theme::COUNT_BADGE_TEXT_PX))
        .font_weight(gpui::FontWeight::MEDIUM);
    let badge = match style {
        CountStyle::Plain => badge
            .rounded(px(theme::COUNT_BADGE_RADIUS_PX))
            .bg(rgb(palette.surface))
            .text_color(rgb(palette.text_muted)),
        CountStyle::Pill => badge
            .border_1()
            .border_color(rgb(palette.border))
            .rounded_full()
            .bg(rgb(palette.surface_sunken))
            .font_family(theme::MONO_FONT_FAMILY)
            .text_color(rgb(palette.text_muted)),
        CountStyle::Tone(tone) => badge
            .border_1()
            .border_color(gpui::transparent_black())
            .rounded_full()
            .bg(theme::tint(tone.color(), theme::COUNT_BADGE_TONE_BG_PERCENT).rgba())
            .font_family(theme::MONO_FONT_FAMILY)
            .text_color(rgb(tone.color())),
    };
    badge.child(count.into())
}
