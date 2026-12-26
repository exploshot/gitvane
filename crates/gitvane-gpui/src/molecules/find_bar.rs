use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Keystroke, SharedString, px};

use super::popover::{DropdownAlign, dropdown_host};
use super::switcher::{SwitcherChoice, choice_row};

use crate::atoms::{ClickHandler, IconButtonKind, IconName, icon_button, search_counter};
use crate::copy;
use crate::element_ids::{
    FIND_BAR_SELECTOR, FIND_CLOSE_ID, FIND_NEXT_ID, FIND_PREVIOUS_ID, FIND_SUGGESTIONS_ID,
    KEY_ENTER, KEY_ESCAPE, find_suggestion_id,
};
use crate::theme;
use gpui_base::{h_flex, v_flex};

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

pub fn filter_suggestion_host(
    bar: Div,
    suggestions: &[&'static str],
    pick: impl Fn(&'static str, &mut App) + 'static,
    dismiss: impl Fn(&mut App) + 'static,
) -> Div {
    let pick = Rc::new(pick);
    let panel = (!suggestions.is_empty()).then(|| {
        v_flex()
            .children(suggestions.iter().copied().map(|prefix| {
                let pick = Rc::clone(&pick);
                choice_row(SwitcherChoice {
                    id: find_suggestion_id(prefix),
                    leading: None,
                    title: SharedString::from(prefix),
                    detail: None,
                    tooltip: SharedString::from(prefix),
                    meta: None,
                    highlighted: false,
                    on_click: Box::new(move |_, _, cx| pick(prefix, cx)),
                })
            }))
            .into_any_element()
    });
    dropdown_host(
        FIND_SUGGESTIONS_ID,
        bar,
        panel,
        theme::PR_QUERY_SUGGESTIONS_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(cx),
    )
    .flex_1()
    .min_w_0()
}
