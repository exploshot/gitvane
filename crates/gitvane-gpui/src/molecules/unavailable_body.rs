use std::path::Path;

use gpui::prelude::*;
use gpui::{Div, div, rgb};

use crate::copy;
use crate::element_ids::TAB_UNAVAILABLE_BODY_ID;
use crate::theme;

pub fn unavailable_body(path: &Path) -> Div {
    div()
        .debug_selector(|| TAB_UNAVAILABLE_BODY_ID.to_owned())
        .flex()
        .flex_col()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(rgb(theme::palette().text_secondary))
        .child(copy::TAB_UNAVAILABLE_BODY)
        .child(path.display().to_string())
}
