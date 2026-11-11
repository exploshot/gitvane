use gpui::prelude::*;
use gpui::{ElementId, Keystroke, SharedString, Stateful, div, rgb};

use crate::atoms::edited_query;
use crate::element_ids::KEY_ENTER;
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

const LINE_BREAK: char = '\n';

pub fn edited_text(text: &str, keystroke: &Keystroke, multiline: bool) -> Option<String> {
    if multiline && keystroke.key == KEY_ENTER {
        let mut edited = text.to_owned();
        edited.push(LINE_BREAK);
        return Some(edited);
    }
    edited_query(text, keystroke)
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
