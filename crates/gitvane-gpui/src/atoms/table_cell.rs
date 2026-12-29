use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::model::table_width_px;
use crate::theme;

pub fn table_cell(chars: usize, background: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SPACE_6_PX))
        .h_full()
        .w(px(table_width_px(chars, 1)))
        .px(px(theme::SPACE_8_PX))
        .overflow_hidden()
        .whitespace_nowrap()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(background))
}
