use gpui::prelude::*;
use gpui::{Axis, Div, ElementId, Stateful, div, px, rgb};

use crate::theme;

pub fn split_handle(id: impl Into<ElementId>, active: bool, axis: Axis) -> Stateful<Div> {
    let color = if active { theme::palette().accent } else { theme::palette().border };
    let handle = div().id(id).flex_none().bg(rgb(color));
    let handle = match axis {
        Axis::Horizontal => handle.h_full().w(px(theme::SPLIT_HANDLE_WIDTH_PX)).cursor_col_resize(),
        Axis::Vertical => handle.w_full().h(px(theme::SPLIT_HANDLE_WIDTH_PX)).cursor_row_resize(),
    };
    handle.hover(|style| style.bg(rgb(theme::palette().accent)))
}
