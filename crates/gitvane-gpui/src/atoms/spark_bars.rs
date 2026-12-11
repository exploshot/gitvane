use gpui::prelude::*;
use gpui::{Div, div, px, relative, rgb};

use crate::theme::{self, ThemeStyle};

pub fn spark_bars(values: &[f32], color: u32, last_color: u32) -> Div {
    let last = values.len().saturating_sub(1);
    div().flex().items_end().gap(px(theme::INSIGHTS_SPARK_GAP_PX)).size_full().children(
        values.iter().enumerate().map(move |(index, value)| {
            div()
                .flex_1()
                .min_w_0()
                .h(relative(*value))
                .min_h(px(theme::INSIGHTS_SPARK_MIN_PX))
                .radius_sm()
                .bg(rgb(if index == last { last_color } else { color }))
                .opacity(if *value > 0.0 { 1.0 } else { theme::INSIGHTS_SPARK_ZERO_OPACITY })
        }),
    )
}
