use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, rgb};

use crate::atoms::muted_text;
use crate::theme;

pub fn metric_tile(label: &'static str, value: impl Into<SharedString>, color: u32) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(theme::AGENT_METRIC_TILE_MIN_PX))
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .child(
            div()
                .text_size(px(theme::AGENT_METRIC_VALUE_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(value.into()),
        )
        .child(muted_text(label))
}
