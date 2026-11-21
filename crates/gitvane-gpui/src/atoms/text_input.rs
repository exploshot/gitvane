use gpui::prelude::*;
use gpui::{App, ElementId, Keystroke, SharedString, Stateful, div, rgb};

use crate::atoms::edited_query;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const LINE_BREAK: char = '\n';
const PASTE_KEY: &str = "v";

pub fn pasted_text(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> Option<String> {
    let is_paste =
        keystroke.key == PASTE_KEY && (keystroke.modifiers.platform || keystroke.modifiers.control);
    if !is_paste {
        return None;
    }
    let pasted = cx.read_from_clipboard()?.text()?;
    let accepted: String = if multiline {
        pasted
    } else {
        pasted.chars().filter(|character| !character.is_control()).collect()
    };
    Some(format!("{text}{accepted}"))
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
    text_input_flagged(id, text, placeholder, focused, min_height_px, false)
}

pub fn text_input_flagged(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
    invalid: bool,
) -> Stateful<gpui::Div> {
    let palette = theme::palette();
    let border = match (invalid, focused) {
        (true, _) => palette.danger,
        (false, true) => palette.text_muted,
        (false, false) => palette.control_border,
    };
    input_field(id, text, placeholder, min_height_px, border, palette.surface_sunken)
}

pub fn text_input_embedded(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
) -> Stateful<gpui::Div> {
    let palette = theme::palette();
    let border = if focused { palette.text_muted } else { palette.surface_sunken };
    input_field(id, text, placeholder, min_height_px, border, palette.surface_sunken)
}

fn input_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    min_height_px: f32,
    border: u32,
    fill: u32,
) -> Stateful<gpui::Div> {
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
        .bg(rgb(fill))
        .text_sm()
        .child(shown)
}
