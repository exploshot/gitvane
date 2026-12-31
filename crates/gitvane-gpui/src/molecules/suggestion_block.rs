use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::diff_line;
use crate::copy;
use crate::model::{Emphasis, diff_text};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub fn suggestion_block(
    original: &[String],
    original_emphases: &[Emphasis],
    suggested: &[String],
    suggested_emphases: &[Emphasis],
) -> Div {
    let palette = theme::palette();
    let line_row = |(line, emphasis): (&String, &Emphasis), origin: DiffLineOrigin| {
        diff_line(
            &[None],
            Some(origin),
            false,
            SharedString::from(diff_text(line).into_owned()),
            emphasis,
        )
    };
    let removed =
        original.iter().zip(original_emphases).map(|line| line_row(line, DiffLineOrigin::Deletion));
    let added = suggested
        .iter()
        .zip(suggested_emphases)
        .map(|line| line_row(line, DiffLineOrigin::Addition));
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
    captioned_block(copy::REVIEW_SUGGESTION_LABEL, body)
}

pub fn captioned_block(caption: impl Into<SharedString>, body: impl IntoElement) -> Div {
    let palette = theme::palette();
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
                .child(caption.into()),
        )
        .child(body)
}
