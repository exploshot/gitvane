use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::muted_text;
use crate::element_ids::{DEPENDENCY_SURFACE_ROW, dependency_row_selector};
use crate::model::DependencyRowView;
use crate::molecules::dependency_status_icon;

pub fn dependency_row(row: &DependencyRowView) -> Div {
    let selector = dependency_row_selector(&row.path);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_2()
        .child(dependency_status_icon(DEPENDENCY_SURFACE_ROW, &row.path, row.status))
        .child(div().truncate().child(SharedString::from(row.path.clone())))
        .child(muted_text(SharedString::from(row.summary.clone())))
}
