use std::iter::from_fn;
use std::ops::Range;

use gpui::{HighlightStyle, SharedString, StyledText, rgb};

use crate::theme;

const KEY_JOINER: &str = "-";

fn is_word_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

fn word_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut at = 0;
    from_fn(move || {
        let start = at + text.get(at..)?.find(is_word_char)?;
        let end = start + text.get(start..)?.split(|c| !is_word_char(c)).next()?.len();
        at = end;
        Some(start..end)
    })
}

fn is_issue_number(number: &str) -> bool {
    (1..=theme::ISSUE_KEY_MAX_DIGITS).contains(&number.len())
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn issue_ranges<'a>(
    text: &'a str,
    prefixes: &'a [String],
) -> impl Iterator<Item = Range<usize>> + 'a {
    let pairs = word_ranges(text).scan(None, |previous: &mut Option<Range<usize>>, word| {
        Some(previous.replace(word.clone()).map(|project| (project, word)))
    });
    (!prefixes.is_empty())
        .then(move || {
            pairs.flatten().filter_map(move |(project, number)| {
                let known = text
                    .get(project.clone())
                    .is_some_and(|word| prefixes.iter().any(|prefix| prefix == word));
                let joined = text.get(project.end..number.start) == Some(KEY_JOINER);
                let numeric = text.get(number.clone()).is_some_and(is_issue_number);
                (known && joined && numeric).then_some(project.start..number.end)
            })
        })
        .into_iter()
        .flatten()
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
