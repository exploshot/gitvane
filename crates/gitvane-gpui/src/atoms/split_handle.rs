use gpui::prelude::*;
use gpui::{
    AnyElement, App, Axis, ClickEvent, Div, MouseButton, MouseDownEvent, SharedString, Stateful,
    Window, div, px, rgb,
};

use crate::element_ids::{split_hit_selector, split_line_selector};
use crate::theme;

const GROUP: &str = "split-handle";
const RESET_CLICK_COUNT: usize = 2;

pub fn on_double_click(
    handle: Stateful<Div>,
    action: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    handle.on_click(move |event: &ClickEvent, _, cx| {
        if event.click_count() == RESET_CLICK_COUNT {
            action(cx);
        }
    })
}

pub fn split_pane_handle(
    id: impl Into<SharedString>,
    active: bool,
    axis: Axis,
    begin: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    reset: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    split_handle(id, active, axis).on_mouse_down(MouseButton::Left, begin).on_click(
        move |event: &ClickEvent, window, cx| {
            if event.click_count() == RESET_CLICK_COUNT {
                reset(event, window, cx);
            }
        },
    )
}

pub fn split_handle(id: impl Into<SharedString>, active: bool, axis: Axis) -> Stateful<Div> {
    let palette = theme::palette();
    let id = id.into();
    let line_id = id.clone();
    let hit_id = id.clone();
    let line_color = if active { palette.accent } else { palette.border };
    let line_width = if active { theme::SPLIT_LINE_ACTIVE_PX } else { theme::SPLIT_LINE_WIDTH_PX };
    let line = div()
        .debug_selector(move || split_line_selector(&line_id))
        .bg(rgb(line_color))
        .group_hover(GROUP, |hover| hover.bg(rgb(palette.accent)));
    let hit = div()
        .debug_selector(move || split_hit_selector(&hit_id))
        .id(id)
        .group(GROUP)
        .flex()
        .flex_none();
    match axis {
        Axis::Horizontal => hit
            .h_full()
            .w(px(theme::SPLIT_HIT_WIDTH_PX))
            .justify_center()
            .cursor_col_resize()
            .child(line.h_full().w(px(line_width))),
        Axis::Vertical => hit
            .w_full()
            .h(px(theme::SPLIT_HIT_WIDTH_PX))
            .items_center()
            .cursor_row_resize()
            .child(line.w_full().h(px(line_width))),
    }
}

pub fn split_gutter(handle: Option<Stateful<Div>>) -> AnyElement {
    match handle {
        Some(handle) => handle.into_any_element(),
        None => div().flex_none().w(px(theme::SPLIT_HIT_WIDTH_PX)).into_any_element(),
    }
}
