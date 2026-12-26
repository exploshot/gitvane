use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, ListState, ScrollHandle, Stateful, Window, list, point, px,
};

use crate::atoms::flow_list::{flow_list, flow_window};
use crate::atoms::scroll_area::framed;
use crate::element_ids::{KEY_DOWN, KEY_UP, ROW_LIST_KEY_CONTEXT, SCROLL_FRAME_SUFFIX};
use crate::model::{RowHeights, reveal_span};
use crate::shortcuts::{FocusNext, FocusPrev};
use crate::theme;

pub fn visible_rows(row_px: f32, offset_px: f32, viewport_px: f32, total: usize) -> Range<usize> {
    RowHeights::uniform(total, row_px).window(offset_px, viewport_px, theme::COMMIT_OVERSCAN_ROWS)
}

pub fn scrolled_top(handle: &ScrollHandle, row_px: f32) -> usize {
    (-f32::from(handle.offset().y).min(0.0) / row_px) as usize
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
    reveal_row_after(handle, index, row_px, 0.0);
}

pub fn reveal_row_after(handle: &ScrollHandle, index: usize, row_px: f32, leading_px: f32) {
    let viewport = f32::from(handle.bounds().size.height);
    let offset = -f32::from(handle.offset().y);
    let top = leading_px + index as f32 * row_px;
    let target = reveal_span(top, row_px, viewport, offset);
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
    row_list(flow_list(id, handle, &RowHeights::uniform(total, row_px), window, rows, None))
}

const MAX_ROW_STEPS: usize = 512;

type FocusStep = fn(&mut Window, &mut App);

pub fn row_list<E: InteractiveElement>(list: E) -> E {
    list.key_context(ROW_LIST_KEY_CONTEXT)
        .on_action(|_: &FocusNext, window, cx| {
            leave_rows(Window::focus_next, Window::focus_prev, window, cx)
        })
        .on_action(|_: &FocusPrev, window, cx| {
            leave_rows(Window::focus_prev, Window::focus_next, window, cx)
        })
        .on_key_down(|event, window, cx| {
            let (step, back): (FocusStep, FocusStep) = match event.keystroke.key.as_str() {
                KEY_DOWN => (Window::focus_next, Window::focus_prev),
                KEY_UP => (Window::focus_prev, Window::focus_next),
                _ => return,
            };
            if !event.keystroke.modifiers.modified() {
                step_in_rows(step, back, window, cx);
                cx.stop_propagation();
            }
        })
}

fn step_in_rows(step: FocusStep, back: FocusStep, window: &mut Window, cx: &mut App) -> bool {
    step(window, cx);
    let inside =
        window.context_stack().iter().any(|context| context.contains(ROW_LIST_KEY_CONTEXT));
    if !inside {
        back(window, cx);
    }
    inside
}

fn leave_rows(step: FocusStep, back: FocusStep, window: &mut Window, cx: &mut App) {
    for _ in 0..MAX_ROW_STEPS {
        if !step_in_rows(step, back, window, cx) {
            break;
        }
    }
    cx.propagate();
}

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
    let body = surface
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(list(state.clone(), row).flex_1().min_h_0());
    framed((ElementId::from(id), SCROLL_FRAME_SUFFIX).into(), state, body)
}
