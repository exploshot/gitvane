use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::theme::{self, ThemeStyle};

pub fn color_swatch(color: u32, selected: bool) -> Div {
    let palette = theme::palette();
    div()
        .size(px(theme::COLOR_SWATCH_PX))
        .rounded_full()
        .bg(rgb(color))
        .border(px(theme::COLOR_SWATCH_RING_PX))
        .border_color(rgb(if selected { palette.text } else { palette.border }))
}

pub fn status_dot(color: u32) -> Div {
    div().size(px(theme::STATUS_DOT_PX)).rounded_full().bg(rgb(color))
}

pub fn status_square(color: u32) -> Div {
    div().size(px(theme::STATUS_DOT_PX)).radius_sm().bg(rgb(color))
}

pub fn ring_dot(color: u32, filled: bool) -> Div {
    div()
        .flex_none()
        .size(px(theme::DEPENDENCY_DOT_PX))
        .rounded_full()
        .border(px(theme::DEPENDENCY_DOT_HOLLOW_BORDER_PX))
        .border_color(rgb(color))
        .when(filled, |dot| dot.bg(rgb(color)))
}
