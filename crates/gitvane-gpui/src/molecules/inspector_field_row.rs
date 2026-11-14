use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::muted_text;

pub fn inspector_field_row(
    label: &'static str,
    value: impl Into<SharedString>,
    trailing: Option<Stateful<Div>>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_sm()
        .child(muted_text(label))
        .child(div().min_w_0().truncate().child(value.into()))
        .children(trailing)
}
