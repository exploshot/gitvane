use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::diff_line;
use crate::copy;
use crate::model::{Emphasis, diff_text};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub fn suggestion_block(original: &[String], suggested: &[String]) -> Div {
    let palette = theme::palette();
    let emphasis = Emphasis::default();
    let line_row = |line: &String, origin: DiffLineOrigin| {
        diff_line(
            &[None],
            Some(origin),
            false,
            SharedString::from(diff_text(line).into_owned()),
            &emphasis,
        )
    };
    let removed = original.iter().map(|line| line_row(line, DiffLineOrigin::Deletion));
    let added = suggested.iter().map(|line| line_row(line, DiffLineOrigin::Addition));
    let body = if suggested.is_empty() {
        v_flex().children(removed).child(
            div()
                .px_2()
                .py_1()
                .type_secondary()
                .text_color(rgb(palette.text_muted))
                .child(copy::REVIEW_SUGGESTION_REMOVES_LINES),
        )
    } else {
        v_flex().children(removed).children(added)
    };
    v_flex()
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::RADIUS_MD_PX))
        .overflow_hidden()
        .child(
            div()
                .px_2()
                .py_1()
                .type_secondary()
                .text_color(rgb(palette.text_muted))
                .child(copy::REVIEW_SUGGESTION_LABEL),
        )
        .child(body)
}
