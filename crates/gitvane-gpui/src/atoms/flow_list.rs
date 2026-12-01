use std::ops::Range;

use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, ScrollHandle, Stateful, div, point, px};

use crate::model::{HOffset, RowHeights};
use crate::theme;

pub struct HScroll<'a> {
    pub offset: &'a HOffset,
    pub max_px: f32,
}

pub fn flow_viewport_px(handle: &ScrollHandle, fallback_px: f32) -> f32 {
    let measured = f32::from(handle.bounds().size.height);
    if measured > 0.0 { measured } else { fallback_px }
}

pub fn flow_width_px(handle: &ScrollHandle) -> f32 {
    f32::from(handle.bounds().size.width)
}

pub fn flow_top(handle: &ScrollHandle, heights: &RowHeights) -> usize {
    heights.index_at(-f32::from(handle.offset().y).min(0.0))
}

pub fn flow_window(handle: &ScrollHandle, heights: &RowHeights) -> Range<usize> {
    let viewport =
        flow_viewport_px(handle, theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * heights.row_px());
    if f32::from(handle.bounds().size.height) > 0.0 {
        let offset = handle.offset();
        let deepest = heights.deepest_offset(viewport);
        if -f32::from(offset.y) > deepest {
            handle.set_offset(point(offset.x, px(-deepest)));
        }
    }
    heights.window(-f32::from(handle.offset().y), viewport, theme::COMMIT_OVERSCAN_ROWS)
}

pub fn jump_to_row(handle: &ScrollHandle, heights: &RowHeights, index: usize) {
    handle.set_offset(point(px(0.0), px(-heights.offset_of(index))));
}

pub fn reveal_flow_row(handle: &ScrollHandle, heights: &RowHeights, index: usize) {
    let viewport = f32::from(handle.bounds().size.height);
    let offset = -f32::from(handle.offset().y);
    let target = heights.reveal_offset(index, viewport, offset);
    handle.set_offset(point(px(0.0), px(-target)));
}

fn spacer(height_px: f32) -> Div {
    div().flex_none().h(px(height_px))
}

pub fn flow_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    heights: &RowHeights,
    window: Range<usize>,
    rows: Vec<AnyElement>,
    hscroll: Option<HScroll>,
) -> Stateful<Div> {
    let before = heights.offset_of(window.start);
    let after = heights.total_px() - heights.offset_of(window.end);
    let first = window.start;
    let list = div()
        .id(id)
        .track_scroll(handle)
        .overflow_y_scroll()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(spacer(before))
        .children(rows.into_iter().enumerate().map(|(position, row)| {
            div().flex_none().h(px(heights.height_of(first + position))).child(row)
        }))
        .child(spacer(after));
    match hscroll {
        Some(HScroll { offset, max_px }) => {
            let offset = offset.clone();
            list.restrict_scroll_to_axis().on_scroll_wheel(move |event, window, _| {
                let delta = event.delta.pixel_delta(window.line_height());
                if offset.scroll_by(f32::from(delta.x), max_px) {
                    window.refresh();
                }
            })
        }
        None => list,
    }
}
