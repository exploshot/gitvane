use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    Div, HighlightStyle, Hsla, SharedString, StyledText, UnderlineStyle, div, px, rgb, rgba,
    transparent_black,
};
use shared_types::DiffLineOrigin;

use crate::copy;
use crate::element_ids::{DIFF_GUTTER_SELECTOR, DIFF_MARKER_SELECTOR};
use crate::model::{Emphasis, SyntaxKind, text_runs};
use crate::theme;

pub fn line_background(origin: Option<DiffLineOrigin>) -> u32 {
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

fn change_color(origin: Option<DiffLineOrigin>) -> Option<u32> {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => Some(palette.diff_addition_text),
        Some(DiffLineOrigin::Deletion) => Some(palette.diff_deletion_text),
        Some(DiffLineOrigin::Context) | None => None,
    }
}

pub fn line_foreground(origin: Option<DiffLineOrigin>) -> u32 {
    let palette = theme::palette();
    match origin {
        Some(DiffLineOrigin::Addition) => palette.diff_addition_text,
        Some(DiffLineOrigin::Deletion) => palette.diff_deletion_text,
        Some(DiffLineOrigin::Context) | None => palette.text,
    }
}

pub fn line_bar(origin: Option<DiffLineOrigin>, selected: bool) -> Hsla {
    match (selected, change_color(origin)) {
        (true, _) => rgb(theme::palette().accent).into(),
        (false, Some(color)) => rgb(color).into(),
        (false, None) => transparent_black(),
    }
}

fn marker(origin: Option<DiffLineOrigin>) -> &'static str {
    match origin {
        Some(DiffLineOrigin::Addition) => copy::DIFF_MARKER_ADDITION,
        Some(DiffLineOrigin::Deletion) => copy::DIFF_MARKER_DELETION,
        Some(DiffLineOrigin::Context) | None => copy::DIFF_MARKER_CONTEXT,
    }
}

fn syntax_color(kind: SyntaxKind) -> u32 {
    let palette = theme::palette();
    match kind {
        SyntaxKind::Keyword => palette.accent,
        SyntaxKind::String => palette.teal,
        SyntaxKind::Number => palette.warning,
        SyntaxKind::Comment => palette.text_muted,
    }
}

fn highlights(
    text: &str,
    origin: Option<DiffLineOrigin>,
    emphasis: &Emphasis,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let changed = change_color(origin);
    text_runs(text, emphasis)
        .into_iter()
        .filter_map(|run| {
            let marked = changed.filter(|_| run.changed);
            (run.syntax.is_some() || marked.is_some()).then(|| {
                let style = HighlightStyle {
                    color: run.syntax.map(|kind| rgb(syntax_color(kind)).into()),
                    background_color: marked.map(|color| {
                        rgba(theme::tint(color, theme::DIFF_WORD_CHANGE_PERCENT)).into()
                    }),
                    underline: marked.map(|color| UnderlineStyle {
                        thickness: px(theme::DIFF_WORD_CHANGE_UNDERLINE_PX),
                        color: Some(rgb(color).into()),
                        wavy: false,
                    }),
                    ..HighlightStyle::default()
                };
                (run.range, style)
            })
        })
        .collect()
}

fn gutter(number: Option<u32>) -> Div {
    div()
        .debug_selector(|| DIFF_GUTTER_SELECTOR.to_owned())
        .w(px(theme::DIFF_GUTTER_WIDTH_PX))
        .flex_none()
        .flex()
        .justify_end()
        .px(px(theme::DIFF_GUTTER_PADDING_PX))
        .text_color(rgb(theme::palette().text_muted))
        .children(number.map(|number| SharedString::from(number.to_string())))
}

pub fn diff_line(
    numbers: &[Option<u32>],
    origin: Option<DiffLineOrigin>,
    selected: bool,
    text: SharedString,
    emphasis: &Emphasis,
) -> Div {
    let marks = highlights(&text, origin, emphasis);
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::DIFF_FONT_PX))
        .bg(rgb(line_background(origin)))
        .border_l(px(theme::DIFF_BAR_WIDTH_PX))
        .border_color(line_bar(origin, selected))
        .text_color(rgb(line_foreground(origin)))
        .children(numbers.iter().copied().map(gutter))
        .child(
            div()
                .debug_selector(|| DIFF_MARKER_SELECTOR.to_owned())
                .w(px(theme::DIFF_MARKER_WIDTH_PX))
                .flex_none()
                .flex()
                .justify_center()
                .child(marker(origin)),
        )
        .child(div().flex_1().min_w_0().child(StyledText::new(text).with_highlights(marks)))
}
