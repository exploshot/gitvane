use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, icon, pressable};
use crate::theme;

pub fn icon_button(
    id: &'static str,
    name: IconName,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(theme::CHROME_BUTTON_PX))
            .rounded(px(theme::CHROME_RADIUS_PX))
            .child(icon(name, theme::palette().text_secondary)),
        id,
        enabled,
        on_click,
    )
    .debug_selector(move || id.to_owned())
    .when(enabled, |button| button.hover(|hover| hover.bg(rgb(theme::palette().surface_raised))))
}
