use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, px, rgb};

use crate::atoms::{CountStyle, caps_title, count_pill};
use crate::theme;

pub fn section_caption(title: impl AsRef<str>, count: Option<usize>) -> Div {
    layout::inline(px(theme::SPACE_6_PX))
        .child(caps_title(title).text_color(rgb(theme::palette().text_faint)))
        .children(count.map(|count| count_pill(count.to_string(), CountStyle::Pill)))
}
