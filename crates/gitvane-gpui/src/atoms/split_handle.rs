use gpui::prelude::*;
use gpui::{AnyElement, Axis, Div, SharedString, Stateful, div, px, rgb};

use crate::element_ids::{split_hit_selector, split_line_selector};
use crate::theme;

const GROUP: &str = "split-handle";

fn handle(id: impl Into<SharedString>, active: bool, axis: Axis, hit_px: f32) -> Stateful<Div> {
    let palette = theme::palette();
    let id = id.into();
    let line_selector = split_line_selector(&id);
    let hit_selector = split_hit_selector(&id);
    let line_color = if active { palette.accent } else { palette.border };
    let line = div()
        .debug_selector(move || line_selector)
        .bg(rgb(line_color))
        .group_hover(GROUP, |hover| hover.bg(rgb(palette.accent)));
    let hit = div().debug_selector(move || hit_selector).id(id).group(GROUP).flex().flex_none();
    match axis {
        Axis::Horizontal => hit
            .h_full()
            .w(px(hit_px))
            .justify_center()
            .cursor_col_resize()
            .child(line.h_full().w(px(theme::SPLIT_LINE_WIDTH_PX))),
        Axis::Vertical => hit
            .w_full()
            .h(px(hit_px))
            .items_center()
            .cursor_row_resize()
            .child(line.w_full().h(px(theme::SPLIT_LINE_WIDTH_PX))),
    }
}

pub fn split_handle(id: impl Into<SharedString>, active: bool, axis: Axis) -> Stateful<Div> {
    handle(id, active, axis, theme::SPLIT_HANDLE_WIDTH_PX)
}

pub fn gutter_handle(id: impl Into<SharedString>, active: bool, axis: Axis) -> Stateful<Div> {
    handle(id, active, axis, theme::ISLAND_GAP_PX)
}

pub fn split_gutter(handle: Option<Stateful<Div>>) -> AnyElement {
    match handle {
        Some(handle) => handle.into_any_element(),
        None => div().flex_none().w(px(theme::ISLAND_GAP_PX)).into_any_element(),
    }
}
