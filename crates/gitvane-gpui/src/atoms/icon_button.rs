use gpui::prelude::*;
use gpui::{Div, Rgba, Role, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, IconName, TooltipExt, icon, named, pressable};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconButtonKind {
    Chrome,
    Compact,
    Toggle { pressed: bool },
    Tinted { color: u32 },
}

pub fn icon_button(
    id: impl Into<SharedString>,
    name: IconName,
    label: &'static str,
    kind: IconButtonKind,
    on_click: Option<ClickHandler>,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let palette = theme::palette();
    let hoverable = on_click.is_some() && !matches!(kind, IconButtonKind::Toggle { .. });
    let (frame, color) = match kind {
        IconButtonKind::Chrome => (
            div().size(px(theme::CHROME_BUTTON_PX)).rounded(px(theme::CHROME_RADIUS_PX)),
            palette.text_secondary,
        ),
        IconButtonKind::Compact => (
            div().size(px(theme::SIDEBAR_ACTION_PX)).rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX)),
            palette.text_secondary,
        ),
        IconButtonKind::Tinted { color } => (
            div().size(px(theme::SIDEBAR_ACTION_PX)).rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX)),
            color,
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
            (frame, color)
        }
    };
    named(
        pressable(
            frame.flex().flex_none().items_center().justify_center().child(icon(name, color)),
            id.clone(),
            on_click,
        ),
        Role::Button,
        label,
    )
    .debug_selector(move || id.to_string())
    .hint(label)
    .when(hoverable, |button| button.hover(|hover| hover.bg(rgb(palette.wash_hover))))
}
