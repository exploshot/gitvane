use std::ops::Range;

use gpui::{AnyElement, Div, ElementId, ScrollHandle, Stateful, point, px};

use crate::atoms::flow_list::{flow_list, flow_top, flow_window};
use crate::model::{RowHeights, scroll_into_view};
use crate::theme;

pub fn visible_rows(row_px: f32, offset_px: f32, viewport_px: f32, total: usize) -> Range<usize> {
    RowHeights::uniform(total, row_px).window(offset_px, viewport_px, theme::COMMIT_OVERSCAN_ROWS)
}

pub fn scrolled_top(handle: &ScrollHandle, row_px: f32) -> usize {
    flow_top(handle, &RowHeights::uniform(u32::MAX as usize, row_px))
}

pub fn viewport_rows(handle: &ScrollHandle, row_px: f32) -> usize {
    let measured = f32::from(handle.bounds().size.height);
    let viewport =
        if measured > 0.0 { measured } else { theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * row_px };
    (viewport / row_px).ceil() as usize
}

pub fn scrolled_rows(handle: &ScrollHandle, total: usize, row_px: f32) -> Range<usize> {
    flow_window(handle, &RowHeights::uniform(total, row_px))
}

pub fn reveal_row(handle: &ScrollHandle, index: usize, row_px: f32) {
    let viewport = f32::from(handle.bounds().size.height);
    let offset = -f32::from(handle.offset().y);
    let target = scroll_into_view(index, row_px, viewport, offset);
    handle.set_offset(point(px(0.0), px(-target)));
}

pub fn virtual_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    total: usize,
    window: Range<usize>,
    row_px: f32,
    rows: Vec<AnyElement>,
) -> Stateful<Div> {
    flow_list(id, handle, &RowHeights::uniform(total, row_px), window, rows, None)
}
