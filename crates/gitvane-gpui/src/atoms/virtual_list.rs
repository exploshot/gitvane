use std::ops::Range;

use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, ScrollHandle, Stateful, div, point, px};

use crate::model::scroll_into_view;
use crate::theme;

pub fn visible_rows(row_px: f32, offset_px: f32, viewport_px: f32, total: usize) -> Range<usize> {
    let first = (offset_px.max(0.0) / row_px) as usize;
    let shown = (viewport_px / row_px).ceil() as usize;
    let start = first.saturating_sub(theme::COMMIT_OVERSCAN_ROWS).min(total);
    let end = (first + shown + theme::COMMIT_OVERSCAN_ROWS).min(total);
    start..end
}

pub fn scrolled_top(handle: &ScrollHandle, row_px: f32) -> usize {
    (-f32::from(handle.offset().y).min(0.0) / row_px) as usize
}

fn viewport_px(handle: &ScrollHandle, row_px: f32) -> f32 {
    let measured = f32::from(handle.bounds().size.height);
    if measured > 0.0 { measured } else { theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * row_px }
}

pub fn viewport_rows(handle: &ScrollHandle, row_px: f32) -> usize {
    (viewport_px(handle, row_px) / row_px).ceil() as usize
}

fn clamp_offset(handle: &ScrollHandle, total: usize, row_px: f32) {
    let measured = f32::from(handle.bounds().size.height);
    if measured <= 0.0 {
        return;
    }
    let deepest = (total as f32 * row_px - measured).max(0.0);
    let offset = handle.offset();
    if -f32::from(offset.y) > deepest {
        handle.set_offset(point(offset.x, px(-deepest)));
    }
}

pub fn scrolled_rows(handle: &ScrollHandle, total: usize, row_px: f32) -> Range<usize> {
    clamp_offset(handle, total, row_px);
    visible_rows(row_px, -f32::from(handle.offset().y), viewport_px(handle, row_px), total)
}

pub fn reveal_row(handle: &ScrollHandle, index: usize, row_px: f32) {
    let viewport = f32::from(handle.bounds().size.height);
    let offset = -f32::from(handle.offset().y);
    let target = scroll_into_view(index, row_px, viewport, offset);
    handle.set_offset(point(px(0.0), px(-target)));
}

fn spacer(rows: usize, row_px: f32) -> Div {
    div().flex_none().h(px(rows as f32 * row_px))
}

pub fn virtual_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    total: usize,
    window: Range<usize>,
    row_px: f32,
    rows: Vec<AnyElement>,
) -> Stateful<Div> {
    div()
        .id(id)
        .track_scroll(handle)
        .overflow_y_scroll()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(spacer(window.start, row_px))
        .children(rows.into_iter().map(|row| div().flex_none().h(px(row_px)).child(row)))
        .child(spacer(total.saturating_sub(window.end), row_px))
}
