use gpui::prelude::*;
use gpui::{Div, div, px, relative, rgb};

use crate::theme;

fn track() -> Div {
    div()
        .flex_none()
        .w(px(theme::PROGRESS_TRACK_WIDTH_PX))
        .h(px(theme::PROGRESS_TRACK_HEIGHT_PX))
        .overflow_hidden()
        .rounded_full()
        .bg(rgb(theme::palette().border))
}

fn fill(fraction: f32, color: u32) -> Div {
    div().h_full().w(relative(fraction)).rounded_full().bg(rgb(color))
}

fn percent_fraction(percent: u8) -> f32 {
    f32::from(percent) / theme::PROGRESS_FULL_PERCENT
}

pub fn progress_bar(percent: u8) -> Div {
    track().child(fill(percent_fraction(percent), theme::palette().accent))
}

pub fn toned_bar(percent: u8, color: u32) -> Div {
    track().w_full().child(fill(percent_fraction(percent), color))
}

pub fn progress_bar_indeterminate() -> Div {
    track().child(fill(theme::PROGRESS_INDETERMINATE_FRACTION, theme::palette().accent))
}
