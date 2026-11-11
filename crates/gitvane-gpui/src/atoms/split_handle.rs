use gpui::prelude::*;
use gpui::{AnyElement, Axis, Div, ElementId, Stateful, div, px, rgb};

use crate::theme;

fn handle(
    id: impl Into<ElementId>,
    active: bool,
    axis: Axis,
    thickness_px: f32,
    resting: Option<u32>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let handle = div().id(id).flex_none();
    let handle = match axis {
        Axis::Horizontal => handle.h_full().w(px(thickness_px)).cursor_col_resize(),
        Axis::Vertical => handle.w_full().h(px(thickness_px)).cursor_row_resize(),
    };
    let handle = match (active, resting) {
        (true, _) => handle.bg(rgb(palette.accent)),
        (false, Some(color)) => handle.bg(rgb(color)),
        (false, None) => handle,
    };
    handle.hover(|style| style.bg(rgb(palette.accent)))
}

pub fn split_handle(id: impl Into<ElementId>, active: bool, axis: Axis) -> Stateful<Div> {
    handle(id, active, axis, theme::SPLIT_HANDLE_WIDTH_PX, Some(theme::palette().border))
}

pub fn gutter_handle(id: impl Into<ElementId>, active: bool, axis: Axis) -> Stateful<Div> {
    handle(id, active, axis, theme::ISLAND_GAP_PX, None)
}

pub fn split_gutter(handle: Option<Stateful<Div>>) -> AnyElement {
    match handle {
        Some(handle) => handle.into_any_element(),
        None => div().flex_none().w(px(theme::ISLAND_GAP_PX)).into_any_element(),
    }
}
