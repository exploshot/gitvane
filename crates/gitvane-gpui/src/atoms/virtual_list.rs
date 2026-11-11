use std::ops::Range;

use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, ScrollHandle, Stateful, div, px};

use crate::theme;

pub fn visible_rows(offset_px: f32, viewport_px: f32, total: usize) -> Range<usize> {
    let first = (offset_px.max(0.0) / theme::COMMIT_ROW_HEIGHT_PX) as usize;
    let shown = (viewport_px / theme::COMMIT_ROW_HEIGHT_PX).ceil() as usize;
    let start = first.saturating_sub(theme::COMMIT_OVERSCAN_ROWS).min(total);
    let end = (first + shown + theme::COMMIT_OVERSCAN_ROWS).min(total);
    start..end
}

fn viewport_px(handle: &ScrollHandle) -> f32 {
    let measured = f32::from(handle.bounds().size.height);
    if measured > 0.0 {
        measured
    } else {
        theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * theme::COMMIT_ROW_HEIGHT_PX
    }
}

pub fn viewport_rows(handle: &ScrollHandle) -> usize {
    (viewport_px(handle) / theme::COMMIT_ROW_HEIGHT_PX).ceil() as usize
}

pub fn scrolled_rows(handle: &ScrollHandle, total: usize) -> Range<usize> {
    visible_rows(-f32::from(handle.offset().y), viewport_px(handle), total)
}

fn spacer(rows: usize) -> Div {
    div().flex_none().h(px(rows as f32 * theme::COMMIT_ROW_HEIGHT_PX))
}

pub fn virtual_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    total: usize,
    window: Range<usize>,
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
        .child(spacer(window.start))
        .children(
            rows.into_iter()
                .map(|row| div().flex_none().h(px(theme::COMMIT_ROW_HEIGHT_PX)).child(row)),
        )
        .child(spacer(total.saturating_sub(window.end)))
}
