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
        .px(px(theme::SPACE_12_PX))
        .bg(rgb(theme::composite(palette.diff_surface, palette.diff_hunk_bg)))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::TYPE_ROW_SECONDARY_PX))
        .text_color(rgb(palette.text_muted))
}

pub fn hunk_header(
    fold: Option<AnyElement>,
    text: SharedString,
    action: Option<AnyElement>,
) -> Div {
    let title = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap_2()
        .children(fold)
        .child(div().truncate().child(text));
    hunk_band().justify_between().gap_2().child(title).children(action)
}
