use gpui::prelude::*;
use gpui::{App, ElementId, Keystroke, SharedString, Stateful, div, rgb};

use crate::atoms::search_field::edit;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_TAB};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const LINE_BREAK: char = '\n';

pub fn edited_text(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> Option<String> {
    if multiline && keystroke.key == KEY_ENTER {
        let mut edited = text.to_owned();
        edited.push(LINE_BREAK);
        return Some(edited);
    }
    edit(text.to_owned(), keystroke, multiline, cx)
}

pub enum FieldKey {
    Submit,
    Next,
    Leave,
    Edit(String),
    Idle,
}

pub fn field_key(text: &str, keystroke: &Keystroke, multiline: bool, cx: &App) -> FieldKey {
    match keystroke.key.as_str() {
        KEY_ENTER if !multiline => FieldKey::Submit,
        KEY_TAB => FieldKey::Next,
        KEY_ESCAPE => FieldKey::Leave,
        _ => match edited_text(text, keystroke, multiline, cx) {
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
