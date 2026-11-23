use gpui::prelude::*;
use gpui::{Div, SharedString, div};

pub fn log_row(text: SharedString) -> Div {
    div().overflow_hidden().whitespace_nowrap().text_xs().child(text)
}
