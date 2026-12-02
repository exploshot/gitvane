use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};
use gpui_base::v_flex;

use super::inspector_field_row::labelled_row;

pub struct DetailRow {
    pub label: &'static str,
    pub value: AnyElement,
}

impl DetailRow {
    pub fn text(label: &'static str, value: impl Into<SharedString>) -> Self {
        Self { label, value: div().min_w_0().child(value.into()).into_any_element() }
    }

    pub fn element(label: &'static str, value: impl IntoElement) -> Self {
        Self { label, value: value.into_any_element() }
    }
}

pub fn details_grid(selector: &'static str, rows: impl IntoIterator<Item = DetailRow>) -> Div {
    v_flex()
        .debug_selector(move || selector.to_owned())
        .gap_1()
        .children(rows.into_iter().map(|row| labelled_row(row.label, row.value)))
}
