use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::muted_text;
use crate::copy;
use crate::theme;

fn column(heading: &'static str, value: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w(px(theme::COLUMN_WIDTH_PX))
        .child(muted_text(heading))
        .child(div().text_sm().child(SharedString::from(value.to_owned())))
}

pub fn row_columns(head: &str, changes: &str, sync: &str) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_4()
        .child(column(copy::COLUMN_BRANCH, head))
        .child(column(copy::COLUMN_CHANGES, changes))
        .child(column(copy::COLUMN_SYNC, sync))
}
