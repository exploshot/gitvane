use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::copy;
use crate::element_ids::{column_label_selector, row_cell_selector};
use crate::theme;

fn column(width: f32) -> Div {
    div().w(px(width)).max_w_full().flex_none()
}

pub fn name_column() -> Div {
    div().flex_1().min_w(px(theme::NAME_MIN_WIDTH_PX))
}

pub fn main_columns() -> Div {
    name_column().flex().flex_wrap().gap(px(theme::CELL_GAP_PX))
}

pub fn action_column() -> Div {
    column(theme::ACTION_WIDTH_PX)
}

pub fn data_span() -> Div {
    column(theme::DATA_SPAN_WIDTH_PX).flex().flex_wrap().gap(px(theme::CELL_GAP_PX))
}

fn cell(width: f32, selector: String, text: impl Into<SharedString>) -> Div {
    column(width).truncate().debug_selector(move || selector).child(text.into())
}

fn row_cell(width: f32, path: &str, label: &str, text: &str) -> Div {
    cell(width, row_cell_selector(path, label), text.to_owned())
}

fn label_cell(width: f32, label: &'static str) -> Div {
    cell(width, column_label_selector(label), label)
}

pub fn row_cells(path: &str, head: &str, changes: &str, sync: &str) -> Div {
    data_span()
        .text_sm()
        .child(row_cell(theme::BRANCH_WIDTH_PX, path, copy::COLUMN_BRANCH, head))
        .child(row_cell(theme::CHANGES_WIDTH_PX, path, copy::COLUMN_CHANGES, changes))
        .child(row_cell(theme::SYNC_WIDTH_PX, path, copy::COLUMN_SYNC, sync))
}

pub fn column_labels() -> Div {
    let action_selector = column_label_selector(copy::COLUMN_ACTION);
    let name_selector = column_label_selector(copy::COLUMN_REPOSITORY);
    div()
        .flex()
        .gap(px(theme::CELL_GAP_PX))
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .border_t_1()
        .border_color(rgb(theme::PANEL_BORDER))
        .text_xs()
        .text_color(rgb(theme::TEXT_MUTED))
        .child(column(theme::ROW_LEADING_WIDTH_PX))
        .child(
            main_columns()
                .child(
                    name_column()
                        .debug_selector(move || name_selector)
                        .child(copy::COLUMN_REPOSITORY),
                )
                .child(
                    data_span()
                        .child(label_cell(theme::BRANCH_WIDTH_PX, copy::COLUMN_BRANCH))
                        .child(label_cell(theme::CHANGES_WIDTH_PX, copy::COLUMN_CHANGES))
                        .child(label_cell(theme::SYNC_WIDTH_PX, copy::COLUMN_SYNC)),
                ),
        )
        .child(
            action_column()
                .flex()
                .justify_end()
                .debug_selector(move || action_selector)
                .child(copy::COLUMN_ACTION),
        )
}
