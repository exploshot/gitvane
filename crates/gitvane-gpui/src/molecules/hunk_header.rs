use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::theme;

pub fn hunk_header(text: &str, action: Option<AnyElement>) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .justify_between()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .bg(rgb(theme::DIFF_HUNK_BG))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_xs()
        .text_color(rgb(theme::TEXT_MUTED))
        .child(div().truncate().child(SharedString::from(text.to_owned())))
        .children(action)
}
