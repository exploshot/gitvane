use gpui::prelude::*;
use gpui::{rgb, transparent_black};

use crate::atoms::{Avatar, avatar};
use crate::theme;

pub fn step_circle(number: usize) -> Avatar {
    let palette = theme::palette();
    avatar(number.to_string(), theme::MULTIPLAN_STEP_CIRCLE_PX)
        .bg(transparent_black())
        .border_1()
        .border_color(rgb(palette.control_border))
        .text_color(rgb(palette.text_muted))
}
