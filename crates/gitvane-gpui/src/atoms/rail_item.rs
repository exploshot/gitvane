use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, px, rgb};

use crate::theme;

const RAIL_ITEM_SIZE_PX: f32 = 40.0;

pub fn rail_item(
    id: impl Into<ElementId>,
    glyph: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(RAIL_ITEM_SIZE_PX))
        .rounded_md()
        .text_color(rgb(if active { theme::TEXT } else { theme::TEXT_MUTED }))
        .bg(rgb(if active { theme::SURFACE_RAISED } else { theme::SURFACE }))
        .child(glyph.into())
}
