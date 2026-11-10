use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Window, div, px};

use crate::atoms::text_action;
use crate::model::WorkingRow;
use crate::molecules::changed_file_row;
use crate::theme;

pub fn working_tree_row(
    row_id: impl Into<ElementId>,
    action_id: impl Into<ElementId>,
    row: &WorkingRow,
    selected: bool,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .size_full()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(changed_file_row(row_id, &row.entry, selected, on_select)),
        )
        .children(row.group.action_label().map(|label| {
            div()
                .flex_none()
                .px(px(theme::PANEL_PADDING_X_PX))
                .child(text_action(action_id, label, true, on_toggle))
        }))
}
