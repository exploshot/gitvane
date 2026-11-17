use std::ops::Range;

use gitvane_core::issue_references::parse_issue_references;
use gpui::{HighlightStyle, SharedString, StyledText, rgb};

use crate::theme;

pub fn issue_ranges<'a>(
    text: &'a str,
    prefixes: &'a [String],
) -> impl Iterator<Item = Range<usize>> + 'a {
    (!prefixes.is_empty())
        .then(|| parse_issue_references(text))
        .into_iter()
        .flatten()
        .filter(move |reference| reference.is_bound_to(prefixes))
        .map(|reference| reference.range)
}

pub fn issue_text(text: impl Into<SharedString>, prefixes: &[String]) -> StyledText {
    let text: SharedString = text.into();
    let palette = theme::palette();
    let highlight = HighlightStyle {
        color: Some(rgb(palette.accent).into()),
        background_color: Some(palette.accent_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    let marks = issue_ranges(&text, prefixes).map(|range| (range, highlight));
    StyledText::new(text.clone()).with_highlights(marks)
}
