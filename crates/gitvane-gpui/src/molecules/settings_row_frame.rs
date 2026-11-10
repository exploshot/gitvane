use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};

use crate::atoms::section_title;
use crate::theme;

pub fn settings_row_frame(
    selector: String,
    details: impl IntoIterator<Item = AnyElement>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(div().flex().flex_col().gap_1().min_w_0().children(details))
        .child(div().flex().items_center().gap_3().children(controls))
}

pub fn label_actions_row(
    label: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(section_title(label))
        .child(div().flex().items_center().gap_3().children(actions))
}
