use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button};
use crate::copy;
use crate::element_ids::{FIND_BAR_SELECTOR, FIND_CLOSE_ID, FIND_NEXT_ID, FIND_PREVIOUS_ID};
use crate::theme;

pub struct FindBarHandlers {
    pub previous: ClickHandler,
    pub next: ClickHandler,
    pub close: ClickHandler,
}

pub fn find_bar(
    input: Stateful<Div>,
    counter: SharedString,
    stepping: bool,
    handlers: FindBarHandlers,
) -> Div {
    let palette = theme::palette();
    div()
        .debug_selector(|| FIND_BAR_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_1()
        .rounded(px(theme::CENTRE_TAB_RADIUS_PX))
        .bg(palette.accent_bg.rgba())
        .child(input)
        .child(div().flex_none().text_color(rgb(palette.text_muted)).child(counter))
        .child(icon_button(
            FIND_PREVIOUS_ID,
            IconName::ChevronUp,
            copy::FIND_PREVIOUS,
            IconButtonKind::Compact { enabled: stepping },
            handlers.previous,
        ))
        .child(icon_button(
            FIND_NEXT_ID,
            IconName::ChevronDown,
            copy::FIND_NEXT,
            IconButtonKind::Compact { enabled: stepping },
            handlers.next,
        ))
        .child(icon_button(
            FIND_CLOSE_ID,
            IconName::X,
            copy::FIND_CLOSE,
            IconButtonKind::Compact { enabled: true },
            handlers.close,
        ))
}
