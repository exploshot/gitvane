use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::theme;

fn background(origin: Option<DiffLineOrigin>) -> u32 {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => {
            theme::composite(palette.diff_surface, palette.diff_addition_bg)
        }
        Some(DiffLineOrigin::Deletion) => {
            theme::composite(palette.diff_surface, palette.diff_deletion_bg)
        }
        Some(DiffLineOrigin::Context) | None => palette.diff_surface,
    }
}

fn selected_background() -> u32 {
    theme::palette().diff_selected_bg
}

fn foreground(origin: Option<DiffLineOrigin>) -> u32 {
    match origin {
        Some(DiffLineOrigin::Addition) => theme::palette().diff_addition_text,
        Some(DiffLineOrigin::Deletion) => theme::palette().diff_deletion_text,
        Some(DiffLineOrigin::Context) | None => theme::palette().text,
    }
}

fn gutter(number: Option<u32>) -> Div {
    div()
        .w(px(theme::DIFF_GUTTER_WIDTH_PX))
        .flex_none()
        .flex()
        .justify_end()
        .pr_2()
        .text_color(rgb(theme::palette().text_muted))
        .children(number.map(|number| SharedString::from(number.to_string())))
}

pub fn diff_line(
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    selected: bool,
    text: SharedString,
) -> Div {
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
        .bg(rgb(background(origin)))
        .when(selected, |line| line.bg(rgb(selected_background())))
        .children(numbers.iter().copied().map(gutter))
        .child(div().flex_1().min_w_0().text_color(rgb(foreground(origin))).child(text))
}
