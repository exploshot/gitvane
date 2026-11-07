use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::theme;

pub fn status_dot(color: u32) -> Div {
    div().size(px(theme::STATUS_DOT_PX)).rounded_full().bg(rgb(color))
}
