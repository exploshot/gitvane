use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, HighlightStyle, ScrollHandle, SharedString, Stateful,
    StyledText, Window, canvas, div, point, px, rgb,
};

use crate::atoms::scroll_area::scrollbar_frame;
use crate::element_ids::SCROLL_FRAME_SUFFIX;
use crate::model::{HOffset, RowHeights, WrappedText};
use crate::theme;

pub struct HScroll<'a> {
    pub offset: &'a HOffset,
    pub max_px: f32,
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

pub fn flow_window_after(
    handle: &ScrollHandle,
    heights: &RowHeights,
    leading_px: f32,
) -> Range<usize> {
    let viewport =
        flow_viewport_px(handle, theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * heights.row_px());
    let offset = (-f32::from(handle.offset().y) - leading_px).max(0.0);
    let offset = offset.min(heights.deepest_offset(viewport));
    heights.window(offset, viewport, theme::COMMIT_OVERSCAN_ROWS)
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
    flow_window_after(handle, heights, 0.0)
}

pub fn flow_leading_px(handle: &ScrollHandle, child: usize) -> f32 {
    match (handle.bounds_for_item(0), handle.bounds_for_item(child)) {
        (Some(first), Some(list)) => f32::from(list.origin.y - first.origin.y),
        _ => 0.0,
    }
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

pub fn hscrollbar(handle: &ScrollHandle, hscroll: &HScroll) -> Option<Div> {
    if hscroll.max_px <= 0.0 {
        return None;
    }
    let viewport = flow_width_px(handle);
    let thumb =
        (viewport * viewport / (viewport + hscroll.max_px)).max(theme::HSCROLLBAR_MIN_THUMB_PX);
    let left = hscroll.offset.clamped(hscroll.max_px) / hscroll.max_px * (viewport - thumb);
    Some(
        div().absolute().left_0().right_0().bottom_0().h(px(theme::HSCROLLBAR_HEIGHT_PX)).child(
            div()
                .absolute()
                .left(px(left))
                .w(px(thumb))
                .h_full()
                .rounded_full()
                .bg(rgb(theme::palette().text_faint)),
        ),
    )
}

fn spacer(height_px: f32) -> Div {
    div().flex_none().h(px(height_px))
}

pub fn flow_rows(heights: &RowHeights, window: Range<usize>, rows: Vec<AnyElement>) -> Div {
    let before = heights.offset_of(window.start);
    let after = heights.total_px() - heights.offset_of(window.end);
    let first = window.start;
    div()
        .flex()
        .flex_col()
        .child(spacer(before))
        .children(rows.into_iter().enumerate().map(|(position, row)| {
            div().flex_none().h(px(heights.height_of(first + position))).child(row)
        }))
        .child(spacer(after))
}

pub fn flow_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    heights: &RowHeights,
    window: Range<usize>,
    rows: Vec<AnyElement>,
    hscroll: Option<HScroll>,
) -> Stateful<Div> {
    framed_rows(id.into(), handle, heights.row_px(), flow_rows(heights, window, rows), hscroll)
}

pub fn covered_list(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    heights: &RowHeights,
    window: Range<usize>,
    rows: Vec<AnyElement>,
    covered_px: f32,
) -> Stateful<Div> {
    let body = div()
        .flex()
        .flex_col()
        .child(spacer(covered_px))
        .child(flow_rows(heights, window, rows).flex_none().min_h_full());
    framed_rows(id.into(), handle, heights.row_px(), body, None)
}

fn framed_rows(
    id: ElementId,
    handle: &ScrollHandle,
    row_px: f32,
    body: Div,
    hscroll: Option<HScroll>,
) -> Stateful<Div> {
    let frame_id = (id.clone(), SCROLL_FRAME_SUFFIX);
    let selector_id = id.clone();
    let list = body.id(id).debug_selector(move || selector_id.to_string());
    let list = match hscroll {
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
    };
    scrollbar_frame(frame_id, handle, list).child(outgrown_probe(handle, row_px))
}

fn outgrown_probe(handle: &ScrollHandle, row_px: f32) -> impl IntoElement + use<> {
    let built_px = flow_viewport_px(handle, theme::COMMIT_INITIAL_VIEWPORT_ROWS as f32 * row_px);
    let handle = handle.clone();
    canvas(
        move |_, window: &mut Window, cx: &mut App| {
            if f32::from(handle.bounds().size.height) > built_px {
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .flex_none()
    .size_0()
}
