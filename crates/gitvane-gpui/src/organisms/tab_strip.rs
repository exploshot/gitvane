use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::copy;
use crate::theme;

pub fn tab_strip() -> Div {
    div()
        .flex()
        .items_center()
        .h(px(theme::TAB_STRIP_HEIGHT_PX))
        .px_3()
        .border_b_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
        .child(
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(theme::SURFACE_RAISED))
                .text_sm()
                .child(copy::TAB_DASHBOARD),
        )
}
