use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::theme;

pub fn keycap(token: impl Into<SharedString>) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(theme::CONTROL_H_SM_PX))
        .h(px(theme::CONTROL_H_SM_PX))
        .px_1()
        .rounded(px(theme::RADIUS_SM_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .text_size(px(theme::KEYCAP_TEXT_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_color(rgb(palette.text_secondary))
        .child(token.into())
}

pub fn keycaps(tokens: impl IntoIterator<Item = SharedString>) -> Div {
    div().flex().items_center().gap_1().children(tokens.into_iter().map(keycap))
}
