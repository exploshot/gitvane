use gpui::prelude::*;
use gpui::{Div, div, rgb};

use crate::theme;

pub fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .bg(rgb(theme::PANEL_BACKGROUND))
}
