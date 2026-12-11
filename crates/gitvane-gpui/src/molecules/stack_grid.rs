use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::muted_text;
use crate::model::StackGrid;
use crate::theme::ThemeStyle;

pub fn grow_cell() -> Div {
    div().flex_1().min_w_0().truncate()
}

pub fn stack_grid(selector: &'static str, grid: &StackGrid) -> Option<Div> {
    if grid.rows.is_empty() {
        return None;
    }
    Some(
        div()
            .debug_selector(move || selector.to_owned())
            .flex()
            .flex_col()
            .child(
                div().flex().gap_2().px_2().children(
                    grid.headers.iter().map(|header| grow_cell().child(muted_text(*header))),
                ),
            )
            .children(grid.rows.iter().map(|row| {
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .type_primary()
                    .children(row.iter().map(|cell| grow_cell().child(cell.clone())))
            })),
    )
}
