use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::copy;
use crate::element_ids::column_label_selector;
use crate::theme;

const SPAN: f32 = 3.0;

pub fn name_column() -> Div {
    div()
        .flex_grow(1.)
        .flex_shrink(1.)
        .flex_basis(px(theme::NAME_WIDTH_PX))
        .min_w(px(theme::NAME_MIN_WIDTH_PX))
}

pub fn action_column() -> Div {
    div()
        .flex_initial()
        .flex_basis(px(theme::ACTION_WIDTH_PX))
        .min_w(px(theme::ACTION_MIN_WIDTH_PX))
}

pub fn spanning_cell() -> Div {
    div()
        .flex_initial()
        .flex_basis(px(theme::COLUMN_WIDTH_PX * SPAN + theme::CELL_GAP_PX * (SPAN - 1.0)))
        .min_w(px(theme::COLUMN_MIN_CELL_WIDTH_PX * SPAN + theme::CELL_GAP_PX * (SPAN - 1.0)))
        .text_sm()
}

fn cell(text: impl Into<SharedString>) -> Div {
    div()
        .flex_initial()
        .flex_basis(px(theme::COLUMN_WIDTH_PX))
        .min_w(px(theme::COLUMN_MIN_CELL_WIDTH_PX))
        .text_sm()
        .child(text.into())
}

fn label_cell(label: &'static str) -> Div {
    let selector = column_label_selector(label);
    cell(label).text_xs().debug_selector(move || selector)
}

pub fn row_cells(head: &str, changes: &str, sync: &str) -> [Div; 3] {
    [cell(head.to_owned()), cell(changes.to_owned()), cell(sync.to_owned())]
}

pub fn column_labels() -> Div {
    let action_selector = column_label_selector(copy::COLUMN_ACTION);
    let name_selector = column_label_selector(copy::COLUMN_REPOSITORY);
    div()
        .flex()
        .gap_3()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .border_t_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .text_xs()
        .text_color(rgb(theme::TEXT_MUTED))
        .child(div().flex_none().w(px(theme::ROW_LEADING_WIDTH_PX)))
        .child(name_column().debug_selector(move || name_selector).child(copy::COLUMN_REPOSITORY))
        .child(label_cell(copy::COLUMN_BRANCH))
        .child(label_cell(copy::COLUMN_CHANGES))
        .child(label_cell(copy::COLUMN_SYNC))
        .child(
            action_column()
                .flex()
                .justify_end()
                .text_right()
                .debug_selector(move || action_selector)
                .child(copy::COLUMN_ACTION),
        )
}
