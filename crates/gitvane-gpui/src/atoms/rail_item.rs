use gpui::prelude::*;
use gpui::{Div, ElementId, Stateful, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon_sized, selected_row};
use crate::theme;

const RAIL_ITEM_SIZE_PX: f32 = 40.0;

pub fn rail_item(id: impl Into<ElementId>, name: IconName, active: bool) -> Stateful<Div> {
    let rail = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(RAIL_ITEM_SIZE_PX))
        .rounded_md()
        .bg(rgb(theme::palette().surface))
        .child(icon_sized(
            name,
            IconSize::Rail,
            if active { theme::palette().text } else { theme::palette().text_muted },
        ));
    selected_row(rail, active)
}
