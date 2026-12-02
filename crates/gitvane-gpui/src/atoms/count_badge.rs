use gpui::prelude::*;
use gpui::{Div, Rgba, SharedString, div, px, rgb, rgba};

use super::BadgeTone;
use crate::theme;

const TRANSPARENT_BORDER: u32 = 0;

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
        CountStyle::Pill => {
            ringed(badge, rgb(palette.border), rgb(palette.surface_sunken), palette.text_muted)
        }
        CountStyle::Tone(tone) => ringed(
            badge,
            rgba(TRANSPARENT_BORDER),
            theme::tint(tone.color(), theme::COUNT_BADGE_TONE_BG_PERCENT).rgba(),
            tone.color(),
        ),
    };
    badge.child(count.into())
}

fn ringed(badge: Div, border: Rgba, background: Rgba, text: u32) -> Div {
    badge
        .border_1()
        .border_color(border)
        .rounded_full()
        .bg(background)
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(text))
}
