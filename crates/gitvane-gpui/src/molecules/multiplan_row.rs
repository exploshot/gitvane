use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{badge, meta_text};
use crate::element_ids::multiplan_row_selector;
use crate::model::MultiplanRowView;

pub fn multiplan_row(row: &MultiplanRowView) -> Div {
    let selector = multiplan_row_selector(&row.key);
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .child(div().flex().items_center().gap_2().child(meta_text(row.key.clone())).child(
            div().flex_1().min_w_0().truncate().child(SharedString::from(row.title.clone())),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(meta_text(row.repository.clone()))
                .child(meta_text(row.group.clone()))
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone))),
        )
}
