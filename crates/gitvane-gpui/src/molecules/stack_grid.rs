use crate::molecules::content_layout as layout;
use gpui::Div;
use gpui::prelude::*;

use crate::atoms::muted_text;
use crate::model::StackGrid;
use crate::theme::ThemeStyle;

pub fn grow_cell() -> Div {
    layout::flexible().truncate()
}

pub fn stack_grid(selector: &'static str, grid: &StackGrid) -> Option<Div> {
    if grid.rows.is_empty() {
        return None;
    }
    Some(
        gpui_base::v_flex()
            .debug_selector(move || selector.to_owned())
            .child(
                layout::row(layout::NORMAL).px_2().children(
                    grid.headers.iter().map(|header| grow_cell().child(muted_text(*header))),
                ),
            )
            .children(grid.rows.iter().map(|row| {
                layout::row(layout::NORMAL)
                    .px_2()
                    .py_1()
                    .type_primary()
                    .children(row.iter().map(|cell| grow_cell().child(cell.clone())))
            })),
    )
}
