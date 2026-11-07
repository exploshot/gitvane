use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::muted_text;

pub fn empty_state(
    line: &'static str,
    detail: Option<&'static str>,
    selector: &'static str,
) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .py_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().child(SharedString::from(line)))
        .children(detail.map(muted_text))
}
