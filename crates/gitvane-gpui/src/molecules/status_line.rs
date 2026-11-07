use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::muted_text;

pub fn status_line(head: &str, changes: &str, sync: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(muted_text(SharedString::from(head.to_owned())))
        .child(muted_text(SharedString::from(changes.to_owned())))
        .child(muted_text(SharedString::from(sync.to_owned())))
}
