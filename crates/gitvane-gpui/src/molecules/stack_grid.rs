use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, ElementId, FontWeight, Role, Stateful};

use crate::atoms::{ClickHandler, badge, control, meta_text, muted_text};
use crate::copy;
use crate::element_ids::stack_layer_row_selector;
use crate::model::ReviewStackLayer;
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

pub fn stack_layer_row(
    id: impl Into<ElementId>,
    layer: &ReviewStackLayer,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let title = layout::flexible()
        .truncate()
        .when(layer.is_current(), |title| title.font_weight(FontWeight::SEMIBOLD))
        .child(layer.name().to_owned());
    let branch = layer.branch.clone();
    let row = layout::inline(layout::NORMAL)
        .child(title)
        .children(layer.relation.map(|relation| meta_text(relation.label())))
        .children(layer.state.as_ref().map(|state| badge(state.label.clone(), state.tone)))
        .child(match layer.number {
            Some(number) => meta_text(copy::pr_number(number)),
            None => meta_text(copy::COMMON_NO_PULL_REQUEST),
        })
        .debug_selector(move || stack_layer_row_selector(&branch));
    match on_click {
        Some(on_click) => control(row, id, Role::Button, layer.name().to_owned(), Some(on_click)),
        None => row.id(id),
    }
}
