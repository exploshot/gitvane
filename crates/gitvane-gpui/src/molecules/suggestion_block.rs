use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::diff_line;
use crate::copy;
use crate::model::{Emphasis, diff_text};
use crate::theme;
use gpui_base::v_flex;

fn preview_lines(lines: &[String], origin: DiffLineOrigin) -> Vec<Div> {
    let emphasis = Emphasis::default();
    lines
        .iter()
        .map(|line| {
            diff_line(
                &[None],
                Some(origin),
                false,
                SharedString::from(diff_text(line).into_owned()),
                &emphasis,
            )
        })
        .collect()
}

pub fn suggestion_block(original: &[String], suggested: &[String]) -> Div {
    let palette = theme::palette();
    v_flex()
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .overflow_hidden()
        .child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.text_muted))
                .child(copy::REVIEW_SUGGESTION_LABEL),
        )
        .children(preview_lines(original, DiffLineOrigin::Deletion))
        .children(preview_lines(suggested, DiffLineOrigin::Addition))
}
