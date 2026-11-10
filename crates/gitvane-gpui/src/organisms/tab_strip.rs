use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::tab_pill;
use crate::copy;
use crate::theme;

pub fn tab_strip() -> Div {
    div()
        .flex()
        .items_center()
        .flex_none()
        .h(px(theme::TITLEBAR_HEIGHT_PX))
        .pl(px(theme::TITLEBAR_INSET_PX))
        .pr_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .child(tab_pill(div().text_sm().child(copy::TAB_DASHBOARD), true))
}
