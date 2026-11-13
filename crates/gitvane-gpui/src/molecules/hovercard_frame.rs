use gpui::prelude::*;
use gpui::{Div, FontWeight, Stateful, div, px, rgb};

use crate::atoms::HoverHandler;
use crate::theme;

pub fn hovercard_frame(id: &'static str, on_hover: HoverHandler) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
        .text_size(px(theme::COMMIT_CARD_TEXT_PX))
}

pub fn hovercard_header() -> Div {
    div()
        .px(px(theme::COMMIT_CARD_HEADER_PADDING_X_PX))
        .py(px(theme::COMMIT_CARD_HEADER_PADDING_Y_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .text_size(px(theme::COMMIT_CARD_SUMMARY_TEXT_PX))
        .font_weight(FontWeight::SEMIBOLD)
}
