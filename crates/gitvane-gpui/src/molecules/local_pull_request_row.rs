use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{ClickHandler, muted_text, pressable};
use crate::copy;
use crate::model::LocalRowView;

fn local_row_body(row: &LocalRowView) -> Div {
    layout::column(layout::COMPACT)
        .py_1()
        .child(div().child(SharedString::from(row.title.clone())))
        .child(muted_text(SharedString::from(row.reference.clone())))
        .child(muted_text(SharedString::from(format!(
            "{}{}",
            copy::REPO_PR_LOCAL_REVISION,
            row.revision
        ))))
}

pub fn local_pull_request_row(
    id: SharedString,
    row: &LocalRowView,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let selector = id.clone();
    pressable(local_row_body(row), id, on_click).debug_selector(move || selector.to_string())
}
