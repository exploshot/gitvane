use gpui::prelude::*;
use gpui::{App, ElementId, Keystroke, SharedString, Stateful, div, rgb};

use crate::atoms::edited_query;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const LINE_BREAK: char = '\n';
const PASTE_KEY: &str = "v";

pub fn is_paste(keystroke: &Keystroke) -> bool {
    keystroke.key == PASTE_KEY && (keystroke.modifiers.platform || keystroke.modifiers.control)
}

pub fn pasted_text(text: &str, cx: &App) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text()).map(|pasted| format!("{text}{pasted}"))
}

pub fn edited_text(text: &str, keystroke: &Keystroke, multiline: bool) -> Option<String> {
    if multiline && keystroke.key == KEY_ENTER {
        let mut edited = text.to_owned();
        edited.push(LINE_BREAK);
        return Some(edited);
    }
    edited_query(text, keystroke)
}

pub enum FieldKey {
    Submit,
    Next,
    Leave,
    Edit(String),
    Idle,
}

pub fn field_key(text: &str, keystroke: &Keystroke, multiline: bool) -> FieldKey {
    match keystroke.key.as_str() {
        KEY_ENTER if !multiline => FieldKey::Submit,
        KEY_TAB => FieldKey::Next,
        KEY_ESCAPE => FieldKey::Leave,
        _ => match edited_text(text, keystroke, multiline) {
            Some(edited) => FieldKey::Edit(edited),
            None => FieldKey::Idle,
        },
    }
}

pub fn text_input(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
) -> Stateful<gpui::Div> {
    let border = if focused { theme::palette().text_muted } else { theme::palette().border };
    let shown = if text.is_empty() {
        div().text_color(rgb(theme::palette().text_muted)).child(placeholder)
    } else {
        div().flex().flex_col().children(
            text.split(LINE_BREAK).map(|line| div().child(SharedString::from(line.to_owned()))),
        )
    };
    div()
        .id(id)
        .key_context(TEXT_FIELD_CONTEXT)
        .w_full()
        .min_h(gpui::px(min_height_px))
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(theme::palette().surface))
        .text_sm()
        .child(shown)
}
