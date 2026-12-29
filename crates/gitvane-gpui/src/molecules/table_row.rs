use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::theme;

pub fn table_row(marker: &'static str, background: u32, x_px: f32, cells: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_1()
        .h_full()
        .overflow_hidden()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(theme::palette().text))
        .bg(rgb(background))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(theme::DIFF_MARKER_WIDTH_PX))
                .child(marker),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(div().flex().h_full().ml(px(-x_px)).children(cells)),
        )
}
