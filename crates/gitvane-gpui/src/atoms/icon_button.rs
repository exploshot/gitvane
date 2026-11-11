use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, icon, pressable};
use crate::theme;

pub fn icon_button(
    id: impl Into<ElementId>,
    name: IconName,
    pressed: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (background, color) = if pressed {
        (palette.accent_bg, palette.accent)
    } else {
        (palette.background, palette.text_secondary)
    };
    pressable(
        div()
            .flex()
            .items_center()
            .p(px(theme::ICON_BUTTON_PADDING_PX))
            .rounded(px(theme::CENTRE_TAB_RADIUS_PX))
            .bg(rgb(background))
            .child(icon(name, color)),
        id,
        true,
        on_click,
    )
}
