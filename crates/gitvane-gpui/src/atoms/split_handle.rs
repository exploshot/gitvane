use gpui::prelude::*;
use gpui::{AnyElement, Axis, Div, ElementId, Stateful, div, px, rgb};

use crate::theme;

pub fn split_handle(id: impl Into<ElementId>, active: bool, axis: Axis) -> Stateful<Div> {
    let handle = div().id(id).flex_none();
    let handle = match axis {
        Axis::Horizontal => {
            handle.h_full().w(px(theme::ISLAND_HANDLE_WIDTH_PX)).cursor_col_resize()
        }
        Axis::Vertical => handle.w_full().h(px(theme::ISLAND_HANDLE_WIDTH_PX)).cursor_row_resize(),
    };
    let handle = if active { handle.bg(rgb(theme::palette().accent)) } else { handle };
    handle.hover(|style| style.bg(rgb(theme::palette().accent)))
}

pub fn split_gutter(handle: Option<Stateful<Div>>) -> AnyElement {
    match handle {
        Some(handle) => handle.into_any_element(),
        None => div().flex_none().w(px(theme::ISLAND_GAP_PX)).into_any_element(),
    }
}
