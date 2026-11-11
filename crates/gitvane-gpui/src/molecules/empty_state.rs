use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{IconName, icon, muted_text};
use crate::theme;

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

pub fn searched_empty_state(line: &'static str, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .py_4()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .child(icon(IconName::Search, theme::palette().text_muted))
        .child(div().child(SharedString::from(line)))
}
