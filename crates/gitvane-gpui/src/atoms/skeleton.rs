use gpui::prelude::*;
use gpui::{Div, div, px, relative, rgb};

use crate::theme;

pub fn skeleton_line(width_fraction: f32) -> Div {
    div()
        .flex_none()
        .h(px(theme::SKELETON_LINE_HEIGHT_PX))
        .w(relative(width_fraction))
        .rounded_sm()
        .bg(rgb(theme::palette().border))
}

pub fn skeleton_block(widths: &[f32]) -> Div {
    div().flex().flex_col().gap_2().children(widths.iter().copied().map(skeleton_line))
}
