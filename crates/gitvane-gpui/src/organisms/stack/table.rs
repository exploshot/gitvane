use gpui::prelude::*;
use gpui::{Div, div, px};

use super::StackHandler;
use super::common::pill;
use crate::atoms::{
    IconButtonKind, IconName, action_click, icon_button, lane_canvas, meta_text, muted_text,
    pressable,
};
use crate::copy;
use crate::element_ids::{
    STACK_TABLE_SELECTOR, STACK_TRUNK_ROW_SELECTOR, stack_lane_toggle_id, stack_table_cell_id,
    stack_table_row_id,
};
use crate::model::{StackTableRow, StackTrunkRow};
use crate::molecules::grow_cell;
use crate::theme;

fn cell(width_px: f32) -> Div {
    div().flex_none().w(px(width_px)).truncate()
}

fn row_frame() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .h(px(theme::COMMIT_ROW_HEIGHT_PX))
        .flex_none()
        .text_sm()
}

fn table_header() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .child(cell(theme::STACK_NUMBER_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_NUMBER)))
        .child(cell(theme::GRAPH_RAIL_WIDTH_PX).child(muted_text(copy::STACK_COLUMN_LANE)))
        .child(grow_cell().child(muted_text(copy::STACK_COLUMN_BRANCH)))
        .child(cell(theme::STACK_STATE_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_STATE)))
        .child(
            cell(theme::STACK_PARENT_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_PARENT_BASE)),
        )
        .child(cell(theme::STACK_PILLS_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_PILLS)))
}

fn table_row(index: usize, row: &StackTableRow, on_action: &StackHandler) -> Div {
    let palette = theme::palette();
    let marked = |column: &'static str, element: Div| {
        let id = stack_table_cell_id(index, column);
        element.debug_selector(move || id)
    };
    let body = row_frame()
        .when(row.paused, |element| element.bg(palette.running_bg.rgba()))
        .when(row.focused, |element| element.bg(palette.accent_bg.rgba()))
        .child(marked("number", cell(theme::STACK_NUMBER_COLUMN_PX)).child(row.number.clone()))
        .child(marked("lane", cell(theme::GRAPH_RAIL_WIDTH_PX)).child(lane_canvas(
            row.rail.clone(),
            theme::GRAPH_RAIL_WIDTH_PX,
            index,
            None,
        )))
        .child(
            marked("branch", grow_cell())
                .flex()
                .items_center()
                .gap_1()
                .children(row.fold.as_ref().map(|fold| {
                    let (glyph, label) = match fold.collapsed {
                        true => (IconName::ChevronRight, copy::STACK_LANE_EXPAND),
                        false => (IconName::ChevronDown, copy::STACK_LANE_COLLAPSE),
                    };
                    icon_button(
                        stack_lane_toggle_id(index),
                        glyph,
                        label,
                        IconButtonKind::Compact { enabled: true },
                        {
                            let toggle = action_click(on_action, fold.toggle);
                            move |event, window, cx| {
                                cx.stop_propagation();
                                toggle(event, window, cx);
                            }
                        },
                    )
                }))
                .child(div().min_w_0().truncate().child(row.branch.clone()))
                .children(
                    row.fold
                        .as_ref()
                        .filter(|fold| fold.collapsed)
                        .map(|fold| meta_text(fold.hidden.clone())),
                ),
        )
        .child(marked("state", cell(theme::STACK_STATE_COLUMN_PX)).child(pill(&row.state)))
        .child(
            marked("parent", cell(theme::STACK_PARENT_COLUMN_PX))
                .child(muted_text(row.parent_base.clone())),
        )
        .child(
            marked("pills", cell(theme::STACK_PILLS_COLUMN_PX))
                .flex()
                .items_center()
                .gap_1()
                .children(row.pills.iter().map(pill)),
        );
    let selector = stack_table_row_id(index);
    div().debug_selector(move || selector).child(pressable(
        body,
        stack_table_row_id(index),
        true,
        action_click(on_action, row.select),
    ))
}

fn trunk_row(trunk: &StackTrunkRow, index: usize) -> Div {
    row_frame()
        .debug_selector(|| STACK_TRUNK_ROW_SELECTOR.to_owned())
        .child(cell(theme::STACK_NUMBER_COLUMN_PX))
        .child(cell(theme::GRAPH_RAIL_WIDTH_PX).child(lane_canvas(
            trunk.rail.clone(),
            theme::GRAPH_RAIL_WIDTH_PX,
            index,
            None,
        )))
        .child(grow_cell().child(trunk.branch.clone()))
}

pub fn branch_table(
    rows: &[StackTableRow],
    trunk: Option<&StackTrunkRow>,
    on_action: &StackHandler,
) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    Some(
        div()
            .debug_selector(|| STACK_TABLE_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .child(table_header())
            .children(rows.iter().enumerate().map(|(index, row)| table_row(index, row, on_action)))
            .children(trunk.map(|trunk| trunk_row(trunk, rows.len())))
            .child(div().px_2().pt_2().child(meta_text(copy::STACK_LEGEND))),
    )
}
