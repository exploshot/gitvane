use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, ElementId, HighlightStyle, ScrollHandle, SharedString, Stateful, StyledText,
    div, point, px, rgb,
};

use crate::model::{HOffset, RowHeights, WrappedText};
use crate::theme;

#[derive(Clone, Copy)]
pub struct HScroll<'a> {
    pub offset: &'a HOffset,
    pub max_px: f32,
}

pub fn hscroll_bar(handle: &ScrollHandle, scroll: &HScroll<'_>) -> Option<Div> {
    let viewport = flow_width_px(handle);
    (scroll.max_px > 0.0 && viewport > 0.0).then(|| {
        let content = viewport + scroll.max_px;
        let thumb = (viewport * viewport / content).max(theme::HSCROLL_THUMB_MIN_PX).min(viewport);
        let left = (viewport - thumb) * scroll.offset.clamped(scroll.max_px) / scroll.max_px;
        div()
            .absolute()
            .bottom_0()
            .left(px(left))
            .w(px(thumb))
            .h(px(theme::HSCROLL_THUMB_PX))
            .rounded(px(theme::HSCROLL_THUMB_PX / 2.0))
            .bg(rgb(theme::palette().control_border))
    })
}

fn flow_viewport_px(handle: &ScrollHandle, fallback_px: f32) -> f32 {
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

pub fn keep_top(handle: &ScrollHandle, before: &RowHeights, after: &RowHeights) {
    jump_to_row(handle, after, flow_top(handle, before));
}

pub fn wrapped_styled(
    source: SharedString,
    marks: Vec<(Range<usize>, HighlightStyle)>,
    columns: Option<usize>,
) -> (StyledText, WrappedText) {
    let mut wrapped = WrappedText::new(&source, columns);
    let marks: Vec<_> =
        marks.into_iter().map(|(range, style)| (wrapped.shift(&range), style)).collect();
    let text = wrapped.take_text().map_or(source, SharedString::from);
    (StyledText::new(text).with_highlights(marks), wrapped)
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
            list.restrict_scroll_to_axis().on_scroll(move |event, window, _| {
                let delta = event.delta.pixel_delta(window.line_height());
                if offset.scroll_by(f32::from(delta.x), max_px) {
                    window.refresh();
                }
            })
        }
        None => list,
    }
}
