use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, icon, pressable, text_tooltip};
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

pub fn chrome_icon_button(
    id: &'static str,
    name: IconName,
    label: impl Into<SharedString>,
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
    .tooltip(text_tooltip(label))
    .when(enabled, |button| button.hover(|hover| hover.bg(rgb(theme::palette().surface_raised))))
}
