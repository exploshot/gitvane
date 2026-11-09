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

pub fn scrolled_rows(handle: &ScrollHandle, total: usize) -> Range<usize> {
    let measured = f32::from(handle.bounds().size.height);
    let viewport = if measured > 0.0 {
        measured
    } else {
        theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * theme::COMMIT_ROW_HEIGHT_PX
    };
    visible_rows(-f32::from(handle.offset().y), viewport, total)
}

fn spacer(rows: usize) -> Div {
    div().flex_none().h(px(rows as f32 * theme::COMMIT_ROW_HEIGHT_PX))
}

pub fn virtual_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    total: usize,
    row: impl Fn(usize) -> AnyElement,
) -> Stateful<Div> {
    let window = scrolled_rows(handle, total);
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
            window.clone().map(|index| {
                div().flex_none().h(px(theme::COMMIT_ROW_HEIGHT_PX)).child(row(index))
            }),
        )
        .child(spacer(total - window.end))
}
