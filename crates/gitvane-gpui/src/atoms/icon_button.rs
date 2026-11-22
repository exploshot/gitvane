use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Rgba, Role, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, TooltipExt, icon, named, pressable};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconButtonKind {
    Chrome { enabled: bool },
    Compact { enabled: bool },
    Toggle { pressed: bool },
    Tinted { enabled: bool, color: u32 },
}

pub fn icon_button(
    id: impl Into<SharedString>,
    name: IconName,
    label: &'static str,
    kind: IconButtonKind,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let palette = theme::palette();
    let (frame, color, enabled, hoverable) = match kind {
        IconButtonKind::Chrome { enabled } => (
            div().size(px(theme::CHROME_BUTTON_PX)).rounded(px(theme::CHROME_RADIUS_PX)),
            palette.text_secondary,
            enabled,
            enabled,
        ),
        IconButtonKind::Compact { enabled } => (
            div().size(px(theme::SIDEBAR_ACTION_PX)).rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX)),
            palette.text_secondary,
            enabled,
            enabled,
        ),
        IconButtonKind::Tinted { enabled, color } => (
            div().size(px(theme::SIDEBAR_ACTION_PX)).rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX)),
            color,
            enabled,
            enabled,
        ),
        IconButtonKind::Toggle { pressed } => {
            let (background, color): (Rgba, u32) = if pressed {
                (palette.accent_bg.rgba(), palette.accent)
            } else {
                (rgb(palette.background), palette.text_secondary)
            };
            let frame = div()
                .p(px(theme::ICON_BUTTON_PADDING_PX))
                .rounded(px(theme::CENTRE_TAB_RADIUS_PX))
                .bg(background);
            (frame, color, true, false)
        }
    };
    named(
        pressable(
            frame.flex().flex_none().items_center().justify_center().child(icon(name, color)),
            id.clone(),
            enabled,
            on_click,
        ),
        Role::Button,
        label,
    )
    .debug_selector(move || id.to_string())
    .hint(label)
    .when(hoverable, |button| button.hover(|hover| hover.bg(rgb(palette.wash_hover))))
}
