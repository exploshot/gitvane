use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, rgb};

use crate::atoms::{ClickHandler, mono_text, pressable, status_dot};
use crate::theme::ThemeStyle;

pub struct OutlineRow {
    pub dot: u32,
    pub label: SharedString,
    pub label_color: u32,
    pub count: String,
    pub count_color: u32,
}

pub fn outline_row(
    row: OutlineRow,
    id: impl Into<ElementId>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    pressable(
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .type_secondary()
            .text_color(rgb(row.label_color))
            .child(div().flex_none().child(status_dot(row.dot)))
            .child(div().flex_1().min_w_0().child(row.label))
            .child(div().flex_none().child(mono_text(row.count, row.count_color))),
        id,
        on_click,
    )
}
