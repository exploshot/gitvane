use gpui::prelude::*;
use gpui::{Div, FontWeight, Stateful, div, px, rgb};

use crate::theme;

pub fn hovercard_frame(id: &'static str) -> Stateful<Div> {
    div().id(id).debug_selector(|| id.to_owned()).text_size(px(theme::TYPE_CAPTION_PX))
}

pub fn hovercard_header() -> Div {
    div()
        .px(px(theme::SPACE_14_PX))
        .py(px(theme::SPACE_10_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .text_size(px(theme::TYPE_TITLE_PX))
        .font_weight(FontWeight::SEMIBOLD)
}
