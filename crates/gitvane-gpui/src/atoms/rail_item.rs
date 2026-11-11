use gpui::prelude::*;
use gpui::{Div, ElementId, Stateful, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon_sized};
use crate::theme;

const RAIL_ITEM_SIZE_PX: f32 = 40.0;

pub fn rail_item(id: impl Into<ElementId>, name: IconName, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(RAIL_ITEM_SIZE_PX))
        .rounded_md()
        .bg(rgb(if active { theme::palette().surface_raised } else { theme::palette().surface }))
        .child(icon_sized(
            name,
            IconSize::Rail,
            if active { theme::palette().text } else { theme::palette().text_muted },
        ))
}
