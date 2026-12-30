use gpui::prelude::*;
use gpui::{Div, ElementId, Stateful, div, px, rgb};

use crate::atoms::{IconName, IconSize, count_badge, icon_sized, selected_row};
use crate::theme::{self, ThemeStyle};

pub fn rail_item(id: impl Into<ElementId>, name: IconName, active: bool) -> Stateful<Div> {
    let rail = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(theme::RAIL_ITEM_SIZE_PX))
        .radius_md()
        .bg(rgb(theme::palette().surface))
        .child(icon_sized(
            name,
            IconSize::Rail,
            if active { theme::palette().text } else { theme::palette().text_muted },
        ));
    selected_row(rail, active)
}

pub fn counted_rail_item(item: Stateful<Div>, count: usize) -> Stateful<Div> {
    item.flex_col().children((count > 0).then(|| count_badge(count.to_string())))
}
