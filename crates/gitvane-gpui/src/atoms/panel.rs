use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::theme;

pub fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded_md()
        .border(px(theme::PANEL_BORDER_PX))
        .border_color(rgb(theme::palette().panel_border))
        .bg(rgb(theme::palette().panel_background))
}
