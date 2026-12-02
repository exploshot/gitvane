use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{CountStyle, caps_title, count_pill};
use crate::theme;

pub fn section_caption(title: &str, count: Option<usize>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::SECTION_CAPTION_GAP_PX))
        .child(caps_title(title).text_color(rgb(theme::palette().text_faint)))
        .children(count.map(|count| count_pill(count.to_string(), CountStyle::Pill)))
}
