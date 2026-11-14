use std::iter::once;
use std::ops::Range;

use gpui::{HighlightStyle, SharedString, StyledText, rgb};

use crate::theme;

const KEY_JOINER: &str = "-";

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn word_ranges(text: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut start = None;
    for (index, byte) in text.bytes().enumerate().chain(once((text.len(), b' '))) {
        match (start, is_word_byte(byte)) {
            (None, true) => start = Some(index),
            (Some(from), false) => {
                words.push(from..index);
                start = None;
            }
            (None, false) | (Some(_), true) => {}
        }
    }
    words
}

fn is_issue_number(number: &str) -> bool {
    (1..=theme::ISSUE_KEY_MAX_DIGITS).contains(&number.len())
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn issue_ranges(text: &str, prefixes: &[String]) -> Vec<Range<usize>> {
    if prefixes.is_empty() {
        return Vec::new();
    }
    word_ranges(text)
        .windows(2)
        .filter_map(|pair| {
            let [project, number] = pair else {
                return None;
            };
            let known =
                text.get(project.clone()).is_some_and(|word| prefixes.iter().any(|p| p == word));
            let joined = text.get(project.end..number.start) == Some(KEY_JOINER);
            let numeric = text.get(number.clone()).is_some_and(is_issue_number);
            (known && joined && numeric).then(|| project.start..number.end)
        })
        .collect()
}

pub fn issue_text(text: impl Into<SharedString>, prefixes: &[String]) -> StyledText {
    let text: SharedString = text.into();
    let palette = theme::palette();
    let highlight = HighlightStyle {
        color: Some(rgb(palette.accent).into()),
        background_color: Some(palette.accent_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    let marks: Vec<(Range<usize>, HighlightStyle)> =
        issue_ranges(&text, prefixes).into_iter().map(|range| (range, highlight)).collect();
    StyledText::new(text).with_highlights(marks)
}
