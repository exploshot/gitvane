use gpui::prelude::*;
use gpui::{Div, div, px, relative, rgb};

use crate::theme;

const FULL_PERCENT: f32 = 100.0;
const INDETERMINATE_FRACTION: f32 = 0.4;

fn track() -> Div {
    div()
        .flex_none()
        .w(px(theme::PROGRESS_TRACK_WIDTH_PX))
        .h(px(theme::PROGRESS_TRACK_HEIGHT_PX))
        .overflow_hidden()
        .rounded_full()
        .bg(rgb(theme::palette().border))
}

fn fill(fraction: f32) -> Div {
    div().h_full().w(relative(fraction)).rounded_full().bg(rgb(theme::palette().accent))
}

pub fn progress_bar(percent: u8) -> Div {
    track().child(fill(f32::from(percent) / FULL_PERCENT))
}

pub fn progress_bar_indeterminate() -> Div {
    track().child(fill(INDETERMINATE_FRACTION))
}
