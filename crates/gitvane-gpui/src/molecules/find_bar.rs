use gpui::prelude::*;
use gpui::{App, Div, Keystroke, SharedString, Stateful, div, px};

use crate::atoms::{
    ClickHandler, IconButtonKind, IconName, edited_query, icon_button, search_counter,
};
use crate::copy;
use crate::element_ids::{
    FIND_BAR_SELECTOR, FIND_CLOSE_ID, FIND_NEXT_ID, FIND_PREVIOUS_ID, KEY_DOWN, KEY_ENTER,
    KEY_ESCAPE, KEY_UP,
};
use crate::theme;

pub struct FindBarHandlers {
    pub previous: ClickHandler,
    pub next: ClickHandler,
    pub close: ClickHandler,
}

pub enum FindKey {
    Close,
    Step(bool),
    Edit(String),
}

pub fn find_key(query: &str, keystroke: &Keystroke, cx: &App) -> Option<FindKey> {
    match keystroke.key.as_str() {
        KEY_ESCAPE => Some(FindKey::Close),
        KEY_ENTER => Some(FindKey::Step(!keystroke.modifiers.shift)),
        KEY_DOWN => Some(FindKey::Step(true)),
        KEY_UP => Some(FindKey::Step(false)),
        _ => edited_query(query, keystroke, cx).map(FindKey::Edit),
    }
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
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_1()
        .px_1()
        .rounded(px(theme::CENTRE_TAB_RADIUS_PX))
        .bg(palette.accent_bg.rgba())
        .child(input)
        .child(search_counter(counter))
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
