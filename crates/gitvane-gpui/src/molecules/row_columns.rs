use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::copy;
use crate::theme;

fn cell(text: impl Into<SharedString>) -> Div {
    div().w(px(theme::COLUMN_WIDTH_PX)).flex_none().truncate().text_sm().child(text.into())
}

pub fn row_cells(head: &str, changes: &str, sync: &str) -> Div {
    div()
        .flex()
        .gap_3()
        .child(cell(head.to_owned()))
        .child(cell(changes.to_owned()))
        .child(cell(sync.to_owned()))
}

pub fn column_labels() -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .border_t_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .text_xs()
        .text_color(rgb(theme::TEXT_MUTED))
        .child(div().flex_1().min_w_0().child(copy::COLUMN_REPOSITORY))
        .child(
            div()
                .flex()
                .gap_3()
                .child(cell(copy::COLUMN_BRANCH))
                .child(cell(copy::COLUMN_CHANGES))
                .child(cell(copy::COLUMN_SYNC)),
        )
        .child(
            div()
                .w(px(theme::ACTION_WIDTH_PX))
                .flex_none()
                .flex()
                .justify_end()
                .child(copy::COLUMN_ACTION),
        )
}
