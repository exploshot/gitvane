use gpui::prelude::*;
use gpui::{ElementId, Keystroke, SharedString, Stateful, div, rgb};

use crate::atoms::{IconName, icon};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const BACKSPACE_KEY: &str = "backspace";

pub fn edited_query(query: &str, keystroke: &Keystroke) -> Option<String> {
    if keystroke.modifiers.control || keystroke.modifiers.platform {
        return None;
    }
    let mut edited = query.to_owned();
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
    let border = if focused { theme::palette().text_muted } else { theme::palette().border };
    let shown = if text.is_empty() {
        div().text_color(rgb(theme::palette().text_muted)).child(placeholder)
    } else {
        div().child(SharedString::from(text.to_owned()))
    };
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
