use gpui::prelude::*;
use gpui::{App, ClickEvent, ElementId, Keystroke, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, TooltipExt, icon, icon_sized, pressable};
use crate::element_ids::KEY_ESCAPE;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const BACKSPACE_KEY: &str = "backspace";

const PASTE_KEY: &str = "v";

pub fn edited_query(query: &str, keystroke: &Keystroke, cx: &App) -> Option<String> {
    edit(query.to_owned(), keystroke, false, cx)
}

pub(crate) fn edit(
    mut edited: String,
    keystroke: &Keystroke,
    multiline: bool,
    cx: &App,
) -> Option<String> {
    let is_paste =
        keystroke.key == PASTE_KEY && (keystroke.modifiers.platform || keystroke.modifiers.control);
    if !is_paste {
        return typed(edited, keystroke);
    }
    let pasted = cx.read_from_clipboard()?.text()?;
    if multiline {
        edited.push_str(&pasted);
    } else {
        edited.extend(pasted.chars().filter(|character| !character.is_control()));
    }
    Some(edited)
}

pub fn edited_filter(query: &str, keystroke: &Keystroke, cx: &App) -> Option<String> {
    if keystroke.key == KEY_ESCAPE {
        return (!query.is_empty()).then(String::new);
    }
    edited_query(query, keystroke, cx)
}

pub fn typed_query(keystroke: &Keystroke) -> Option<String> {
    typed(String::new(), keystroke)
}

fn typed(mut edited: String, keystroke: &Keystroke) -> Option<String> {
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
    field(id, shown_text().child(SharedString::from(text.to_owned())), focused)
}

pub struct FilterTrailer {
    pub count: SharedString,
    pub clear_id: &'static str,
    pub clear_tooltip: &'static str,
    pub always_shown: bool,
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
    if text.is_empty() && !trailer.always_shown {
        return field;
    }
    let muted = theme::palette().text_muted;
    let selector = trailer.clear_id;
    field.child(div().flex_none().text_color(rgb(muted)).child(trailer.count)).child(
        pressable(
            div()
                .debug_selector(move || selector.to_owned())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(theme::SEARCH_CLEAR_PX)),
            trailer.clear_id,
            true,
            on_clear,
        )
        .hint(trailer.clear_tooltip)
        .child(icon_sized(IconName::X, IconSize::Tiny, muted)),
    )
}

pub fn placeholder_field(
    id: impl Into<ElementId>,
    placeholder: &'static str,
    focused: bool,
) -> Stateful<gpui::Div> {
    field(id, shown_text().text_color(rgb(theme::palette().text_muted)).child(placeholder), focused)
}

fn shown_text() -> gpui::Div {
    div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap()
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
