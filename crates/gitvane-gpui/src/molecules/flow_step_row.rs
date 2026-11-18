use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::meta_text;
use crate::theme;

pub fn flow_step_row(number: usize, label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(
            div()
                .flex_shrink_0()
                .w(px(theme::FLOW_STEP_NUMBER_WIDTH_PX))
                .child(meta_text(SharedString::from(number.to_string()))),
        )
        .child(div().min_w_0().truncate().child(label.into()))
}
