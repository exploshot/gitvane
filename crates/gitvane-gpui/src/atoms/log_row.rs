use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::theme::ThemeStyle;

pub fn log_row(text: SharedString) -> Div {
    div().overflow_hidden().whitespace_nowrap().type_secondary().child(text)
}
