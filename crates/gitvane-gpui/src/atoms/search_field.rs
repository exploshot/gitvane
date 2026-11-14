use gpui::prelude::*;
use gpui::{App, ClickEvent, ElementId, Keystroke, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, icon, icon_sized, pressable, text_tooltip};
use crate::element_ids::KEY_ESCAPE;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const BACKSPACE_KEY: &str = "backspace";

pub fn edited_query(query: &str, keystroke: &Keystroke) -> Option<String> {
    edit(query.to_owned(), keystroke)
}

pub fn edited_filter(query: &str, keystroke: &Keystroke) -> Option<String> {
    if keystroke.key == KEY_ESCAPE {
        return (!query.is_empty()).then(String::new);
    }
    edited_query(query, keystroke)
}

pub fn typed_query(keystroke: &Keystroke) -> Option<String> {
    edit(String::new(), keystroke)
}

fn edit(mut edited: String, keystroke: &Keystroke) -> Option<String> {
    if keystroke.modifiers.control || keystroke.modifiers.platform {
        return None;
    }
    match (keystroke.key.as_str(), &keystroke.key_char) {
        (BACKSPACE_KEY, _) => {
            edited.pop();
        }
        (_, Some(text)) if text.chars().all(|character| !character.is_control()) => {
            edited.push_str(text);
        }
        _ => return None,
    }
    Some(edited)
}

pub fn search_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
) -> Stateful<gpui::Div> {
    if text.is_empty() {
        return placeholder_field(id, placeholder, focused);
    }
    field(id, div().child(SharedString::from(text.to_owned())), focused)
}

pub struct FilterTrailer {
    pub count: SharedString,
    pub clear_id: &'static str,
    pub clear_selector: &'static str,
    pub clear_tooltip: &'static str,
}

pub fn counted_search_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    trailer: FilterTrailer,
    on_clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let field = search_field(id, text, placeholder, focused);
    if text.is_empty() {
        return field;
    }
    let muted = theme::palette().text_muted;
    let selector = trailer.clear_selector;
    field.child(div().flex_1()).child(div().text_color(rgb(muted)).child(trailer.count)).child(
        pressable(
            div()
                .debug_selector(move || selector.to_owned())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(theme::MESSAGE_DISMISS_PX)),
            trailer.clear_id,
            true,
            on_clear,
        )
        .tooltip(text_tooltip(trailer.clear_tooltip))
        .child(icon_sized(IconName::X, IconSize::Tiny, muted)),
    )
}

pub fn placeholder_field(
    id: impl Into<ElementId>,
    placeholder: &'static str,
    focused: bool,
) -> Stateful<gpui::Div> {
    field(id, div().text_color(rgb(theme::palette().text_muted)).child(placeholder), focused)
}

fn field(id: impl Into<ElementId>, shown: gpui::Div, focused: bool) -> Stateful<gpui::Div> {
    let border = if focused { theme::palette().text_muted } else { theme::palette().border };
    div()
        .id(id)
        .key_context(TEXT_FIELD_CONTEXT)
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(theme::palette().surface))
        .text_sm()
        .child(icon(IconName::Search, theme::palette().text_muted))
        .child(shown)
}
