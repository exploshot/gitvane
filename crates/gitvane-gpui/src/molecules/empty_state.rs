use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::muted_text;
use crate::element_ids::RECENTS_EMPTY_SELECTOR;

pub fn empty_state(text: &'static str) -> Div {
    div()
        .debug_selector(|| RECENTS_EMPTY_SELECTOR.to_owned())
        .py_4()
        .child(muted_text(SharedString::from(text)))
}
