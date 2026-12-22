use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, ListState, Stateful, Window, div, list, px};

use crate::atoms::scroll_area::scrollbar_overlay;
use crate::element_ids::SCROLL_FRAME_SUFFIX;

pub fn resize_list(state: &ListState, count: usize, row_px: f32) {
    if state.item_count() == count {
        return;
    }
    let top = state.logical_scroll_top();
    state.reset_with_uniform_height(count, px(row_px));
    state.scroll_to(top);
}

pub fn measured_list(
    id: &'static str,
    state: &ListState,
    surface: Stateful<Div>,
    row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> Stateful<Div> {
    let frame_id = ElementId::from((ElementId::from(id), SCROLL_FRAME_SUFFIX));
    div()
        .id(frame_id.clone())
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            surface
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(list(state.clone(), row).flex_1().min_h_0()),
        )
        .child(scrollbar_overlay(frame_id, state))
}
