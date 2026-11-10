use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::theme;

pub fn hunk_header(text: SharedString, action: Option<AnyElement>) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .justify_between()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .bg(rgb(theme::palette().diff_hunk_bg))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_xs()
        .text_color(rgb(theme::palette().text_muted))
        .child(div().truncate().child(text))
        .children(action)
}
