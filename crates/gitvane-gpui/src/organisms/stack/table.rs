use crate::molecules::content_layout as layout;
use crate::symbols;
use std::rc::Rc;

use gpui::prelude::*;

use gpui::{AnyElement, Div, FontWeight, MouseButton, SharedString, div, px};

use super::common::{ci_word, pill, pull_request_trigger, status_word};
use super::{StackCards, StackHandler, StackTree};
use crate::atoms::{
    BadgeTone, IconButtonKind, IconName, TooltipExt, action_click, action_press, badge, focus_ring,
    icon_button, lane_canvas, lane_tail, meta_text, muted_text, press, pressable, text_action,
};
use crate::copy;
use crate::element_ids::{
    TITLE_ISSUES_ID, stack_lane_toggle_id, stack_open_pr_id, stack_table_cell_id,
    stack_table_row_id,
};
use crate::model::{
    DisplayRail, StackFold, StackRowChange, StackRowPreview, StackTableRow, StackTrunkRow,
};
use crate::molecules::{TitleLinks, grow_cell, linked_title};
use crate::theme::{self, ThemeStyle, Tint};

fn cell(width_px: f32) -> Div {
    div().flex_none().w(px(width_px)).truncate()
}

fn row_frame() -> Div {
    layout::inline(layout::NORMAL)
        .px_2()
        .min_h(px(theme::sized(theme::COMMIT_ROW_HEIGHT_PX)))
        .flex_none()
        .type_primary()
}

fn wrapping_columns(layer: Div, states: [Div; 3]) -> Div {
    layout::inline(layout::NORMAL)
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .child(layer.min_w(px(theme::STACK_LAYER_COLUMN_MIN_PX)))
        .child(layout::inline(layout::NORMAL).flex_wrap().children(states))
}

fn lane_cell(width_px: f32, rail: DisplayRail, row: usize) -> Div {
    gpui_base::v_flex()
        .flex_none()
        .self_stretch()
        .w(px(width_px))
        .child(lane_canvas(rail, width_px, row, None).h_auto().flex_1())
}

fn lane_width_px(rows: &[StackTableRow]) -> f32 {
    let widest = rows.iter().map(|row| row.rail.widest_lane()).fold(0, usize::max);
    theme::GRAPH_LANE_WIDTH_PX * (widest + theme::STACK_LANE_SPARE) as f32
}

fn table_header(lane_px: f32) -> Div {
    layout::inline(layout::NORMAL)
        .px_2()
        .child(cell(theme::STACK_NUMBER_COLUMN_PX).child(muted_text(symbols::STACK_COLUMN_NUMBER)))
        .child(cell(lane_px).child(muted_text(copy::STACK_COLUMN_LANE)))
        .child(wrapping_columns(
            grow_cell().child(muted_text(copy::STACK_COLUMN_LAYER)),
            [
                cell(theme::STACK_PULL_REQUEST_COLUMN_PX)
                    .child(muted_text(copy::STACK_COLUMN_PULL_REQUEST)),
                cell(theme::STACK_CI_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_CI)),
                cell(theme::STACK_SYNC_COLUMN_PX).child(muted_text(copy::STACK_COLUMN_SYNC)),
            ],
        ))
}

fn fold_toggle(index: usize, fold: &StackFold, on_action: &StackHandler) -> impl IntoElement {
    let (glyph, label) = match fold.collapsed {
        true => (IconName::ChevronRight, copy::STACK_LANE_EXPAND),
        false => (IconName::ChevronDown, copy::STACK_LANE_COLLAPSE),
    };
    let toggle = action_click(on_action, fold.toggle);
    icon_button(
        stack_lane_toggle_id(index),
        glyph,
        label,
        IconButtonKind::Compact,
        press(move |event, window, cx| {
            cx.stop_propagation();
            toggle(event, window, cx);
        }),
    )
}

fn fold_slot(index: usize, fold: Option<&StackFold>, on_action: &StackHandler) -> Div {
    div()
        .flex_none()
        .w(px(theme::sized(theme::CONTROL_H_SM_PX)))
        .children(fold.map(|fold| fold_toggle(index, fold, on_action)))
}

fn layer_cell(
    index: usize,
    row: &StackTableRow,
    links: &TitleLinks,
    on_action: &StackHandler,
) -> Div {
    grow_cell()
        .flex()
        .items_center()
        .gap_2()
        .child(fold_slot(index, row.fold.as_ref(), on_action))
        .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(linked_title(
            (TITLE_ISSUES_ID, index),
            row.title.clone(),
            &[],
            Some(links),
        )))
        .child(meta_text(row.branch.clone()).min_w_0().truncate())
        .children(row.here.then(|| badge(copy::STACK_YOU_ARE_HERE, BadgeTone::Accent)))
        .children(
            row.fold
                .as_ref()
                .filter(|fold| fold.collapsed)
                .map(|fold| meta_text(fold.hidden.clone())),
        )
}

fn pull_request_cell(
    index: usize,
    row: &StackTableRow,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Div {
    let cell = gpui_base::h_flex();
    if let Some(linked) = &row.linked {
        let row_id = stack_table_row_id(index);
        return cell.child(pull_request_trigger(linked, &row_id, cards, on_action));
    }
    if let Some(action) = row.show_pull_request {
        return cell.child(text_action(
            stack_open_pr_id(index),
            row.pull_request.label.clone(),
            action_press(on_action, action),
        ));
    }
    match row.preview_submission {
        Some(action) => cell.child(text_action(
            stack_open_pr_id(index),
            copy::STACK_ACTION_PREVIEW_SUBMISSION,
            press(action_click(on_action, action)),
        )),
        None => cell.child(pill(&row.pull_request)),
    }
}

fn sync_cell(index: usize, row: &StackTableRow) -> Div {
    let cell = cell(theme::STACK_SYNC_COLUMN_PX);
    match &row.preview {
        Some(preview) => cell.child(
            div()
                .id(SharedString::from(stack_table_cell_id(index, "preview")))
                .truncate()
                .hint(preview.cell.clone())
                .child(preview.cell.clone()),
        ),
        None => cell.child(status_word(&row.sync)),
    }
}

fn preview_tint(preview: &StackRowPreview) -> Option<Tint> {
    let palette = theme::palette();
    match preview.change {
        StackRowChange::Moves => Some(palette.passed_bg),
        StackRowChange::Conflicts => Some(palette.failed_bg),
        StackRowChange::Waits => Some(palette.running_bg),
        StackRowChange::Stays | StackRowChange::Leaves => None,
    }
}

fn detail_block(lane_px: f32, rail: DisplayRail, lines: &[String]) -> Div {
    let lane = div()
        .relative()
        .flex_none()
        .self_stretch()
        .w(px(lane_px))
        .child(lane_tail(rail).top_0().w(px(lane_px)));
    layout::inline(layout::NORMAL)
        .px_2()
        .child(cell(theme::STACK_NUMBER_COLUMN_PX))
        .child(lane)
        .child(
            gpui_base::v_flex()
                .flex_1()
                .min_w_0()
                .pl_8()
                .children(lines.iter().map(|line| meta_text(line.clone()).truncate())),
        )
}

fn table_row(
    index: usize,
    lane_px: f32,
    row: &StackTableRow,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Div {
    let palette = theme::palette();
    let marked = |column: &'static str, element: Div| {
        let id = stack_table_cell_id(index, column);
        element.debug_selector(move || id)
    };
    let conflicts =
        row.preview.as_ref().is_some_and(|preview| preview.change == StackRowChange::Conflicts);
    let body = row_frame()
        .when(row.paused, |element| element.bg(palette.running_bg.rgba()))
        .when(row.focused && !conflicts, |element| element.bg(palette.accent_bg.rgba()))
        .child(marked("number", cell(theme::STACK_NUMBER_COLUMN_PX)).child(row.number.clone()))
        .child(marked("lane", lane_cell(lane_px, row.rail.clone(), index)))
        .child(wrapping_columns(
            marked("layer", layer_cell(index, row, &cards.links, on_action)),
            [
                marked("pull-request", cell(theme::STACK_PULL_REQUEST_COLUMN_PX))
                    .child(pull_request_cell(index, row, cards, on_action)),
                marked("ci", cell(theme::STACK_CI_COLUMN_PX)).child(ci_word(&row.ci)),
                marked("sync", sync_cell(index, row)),
            ],
        ));
    let row_id = stack_table_row_id(index);
    let row_focus = cards.row_focus(&row_id);
    let selector = row_id.clone();
    let pressed = pressable(body, row_id, press(action_click(on_action, row.select)));
    let details = row
        .preview
        .as_ref()
        .filter(|preview| !preview.details.is_empty())
        .map(|preview| detail_block(lane_px, row.rail.clone(), &preview.details));
    div()
        .debug_selector(move || selector)
        .when_some(row.preview.as_ref().and_then(preview_tint), |element, tint| {
            element.bg(tint.rgba())
        })
        .child(focus_ring(pressed, &row_focus))
        .children(details)
}

fn trunk_row(trunk: &StackTrunkRow, index: usize, lane_px: f32) -> Div {
    row_frame()
        .child(cell(theme::STACK_NUMBER_COLUMN_PX))
        .child(lane_cell(lane_px, trunk.rail.clone(), index))
        .child(grow_cell().child(meta_text(trunk.branch.clone())))
}

pub fn branch_table(
    rows: &[StackTableRow],
    trunk: Option<&StackTrunkRow>,
    tree: &StackTree,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Option<AnyElement> {
    let focus = tree.handle.clone();
    let on_key = Rc::clone(&tree.on_key);
    if rows.is_empty() {
        return None;
    }
    let lane_px = lane_width_px(rows);
    Some(
        div()
            .track_focus(&tree.handle)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
            .on_key_down(move |event, _, cx| on_key(event, cx))
            .flex()
            .flex_col()
            .flex_none()
            .child(table_header(lane_px))
            .children(
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| table_row(index, lane_px, row, cards, on_action)),
            )
            .children(trunk.map(|trunk| trunk_row(trunk, rows.len(), lane_px)))
            .into_any_element(),
    )
}
