use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{ClickHandler, muted_text, pressable};
use crate::model::LocalRowView;
use crate::molecules::{TitleLinks, linked_title};

fn local_row_body(id: SharedString, row: &LocalRowView, links: Option<&TitleLinks>) -> Div {
    layout::column(layout::COMPACT)
        .py_1()
        .child(div().child(linked_title(id, row.title.clone(), &[], links)))
        .child(muted_text(SharedString::from(row.reference.clone())))
}

pub fn local_pull_request_row(
    id: SharedString,
    row: &LocalRowView,
    links: Option<&TitleLinks>,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let selector = id.clone();
    pressable(local_row_body(id.clone(), row, links), id, on_click)
        .debug_selector(move || selector.to_string())
}
