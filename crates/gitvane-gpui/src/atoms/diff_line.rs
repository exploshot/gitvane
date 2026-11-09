use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::theme;

fn background(origin: Option<DiffLineOrigin>) -> Option<u32> {
    match origin {
        Some(DiffLineOrigin::Addition) => Some(theme::DIFF_ADDITION_BG),
        Some(DiffLineOrigin::Deletion) => Some(theme::DIFF_DELETION_BG),
        Some(DiffLineOrigin::Context) | None => None,
    }
}

fn foreground(origin: Option<DiffLineOrigin>) -> u32 {
    match origin {
        Some(DiffLineOrigin::Addition) => theme::SUCCESS,
        Some(DiffLineOrigin::Deletion) => theme::DANGER,
        Some(DiffLineOrigin::Context) | None => theme::TEXT,
    }
}

fn gutter(number: Option<u32>) -> Div {
    div()
        .w(px(theme::DIFF_GUTTER_WIDTH_PX))
        .flex_none()
        .flex()
        .justify_end()
        .pr_2()
        .text_color(rgb(theme::TEXT_MUTED))
        .children(number.map(|number| SharedString::from(number.to_string())))
}

pub fn diff_line(numbers: &[Option<u32>], origin: Option<DiffLineOrigin>, text: &str) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_sm()
        .when_some(background(origin), |line, color| line.bg(rgb(color)))
        .children(numbers.iter().copied().map(gutter))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(foreground(origin)))
                .child(SharedString::from(text.to_owned())),
        )
}
