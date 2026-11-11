use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::theme;

pub fn hunk_band() -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .px(px(theme::DIFF_HEADER_PADDING_X_PX))
        .bg(rgb(theme::composite(palette.diff_surface, palette.diff_hunk_bg)))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::DIFF_FONT_PX))
        .text_color(rgb(palette.diff_hunk_text))
}

pub fn hunk_header(text: SharedString, action: Option<AnyElement>) -> Div {
    hunk_band().justify_between().gap_2().child(div().truncate().child(text)).children(action)
}
