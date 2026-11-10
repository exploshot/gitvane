use gpui::prelude::*;
use gpui::{Div, ElementId, Stateful, div, px, rgb};

use crate::theme;

pub fn split_handle(id: impl Into<ElementId>, active: bool) -> Stateful<Div> {
    let color = if active { theme::palette().accent } else { theme::palette().border };
    div()
        .id(id)
        .flex_none()
        .h_full()
        .w(px(theme::SPLIT_HANDLE_WIDTH_PX))
        .cursor_col_resize()
        .bg(rgb(color))
        .hover(|style| style.bg(rgb(theme::palette().accent)))
}
