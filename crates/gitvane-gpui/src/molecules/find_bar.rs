use gpui::prelude::*;
use gpui::{Div, Keystroke, SharedString, px};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button, search_counter};
use crate::copy;
use crate::element_ids::{
    FIND_BAR_SELECTOR, FIND_CLOSE_ID, FIND_NEXT_ID, FIND_PREVIOUS_ID, KEY_ENTER, KEY_ESCAPE,
};
use crate::theme;
use gpui_base::h_flex;

pub struct FindBarHandlers {
    pub previous: ClickHandler,
    pub next: ClickHandler,
    pub close: ClickHandler,
}

pub enum FindKey {
    Close,
    Step(bool),
}

pub fn find_key(keystroke: &Keystroke) -> Option<FindKey> {
    match keystroke.key.as_str() {
        KEY_ESCAPE => Some(FindKey::Close),
        KEY_ENTER => Some(FindKey::Step(!keystroke.modifiers.shift)),
        _ => None,
    }
}

pub fn find_bar(
    field: impl FnOnce(Div) -> Div,
    scope: Div,
    counter: SharedString,
    stepping: bool,
    handlers: FindBarHandlers,
) -> Div {
    let trailing = h_flex()
        .gap(px(theme::SPACE_HAIRLINE_PX))
        .child(search_counter(counter))
        .child(icon_button(
            FIND_PREVIOUS_ID,
            IconName::ChevronUp,
            copy::FIND_PREVIOUS,
            IconButtonKind::Compact,
            stepping.then_some(handlers.previous),
        ))
        .child(icon_button(
            FIND_NEXT_ID,
            IconName::ChevronDown,
            copy::FIND_NEXT,
            IconButtonKind::Compact,
            stepping.then_some(handlers.next),
        ))
        .child(icon_button(
            FIND_CLOSE_ID,
            IconName::X,
            copy::FIND_CLOSE,
            IconButtonKind::Compact,
            Some(handlers.close),
        ));
    h_flex()
        .debug_selector(|| FIND_BAR_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .gap(px(theme::SPACE_8_PX))
        .child(field(trailing).flex_1().min_w(px(theme::FIND_FIELD_MIN_WIDTH_PX)))
        .child(scope.flex_none())
}
