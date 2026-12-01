use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::diff_line;
use crate::copy;
use crate::model::{Emphasis, diff_text};
use crate::theme;
use gpui_base::v_flex;

pub fn suggestion_block(suggested: &[String]) -> Div {
    let palette = theme::palette();
    let emphasis = Emphasis::default();
    let body = if suggested.is_empty() {
        v_flex().child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.text_muted))
                .child(copy::REVIEW_SUGGESTION_REMOVES_LINES),
        )
    } else {
        v_flex().children(suggested.iter().map(|line| {
            diff_line(
                &[None],
                Some(DiffLineOrigin::Addition),
                false,
                SharedString::from(diff_text(line).into_owned()),
                &emphasis,
            )
        }))
    };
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
        .child(body)
}
