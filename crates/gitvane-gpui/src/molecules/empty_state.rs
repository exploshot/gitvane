use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::muted_text;

pub fn empty_state(text: &'static str, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .py_4()
        .child(muted_text(SharedString::from(text)))
}
