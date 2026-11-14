use std::iter::once;
use std::ops::Range;

use gpui::{HighlightStyle, SharedString, StyledText, rgb};

use crate::theme;

const KEY_JOINER: u8 = b'-';
const KEY_PROJECT_JOINER: u8 = b'_';

fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == KEY_PROJECT_JOINER || byte == KEY_JOINER
}

fn is_project_byte(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == KEY_PROJECT_JOINER
}

fn is_issue_key(word: &str) -> bool {
    let Some((project, number)) = word.rsplit_once(char::from(KEY_JOINER)) else {
        return false;
    };
    let mut project = project.bytes();
    project.next().is_some_and(|first| first.is_ascii_uppercase())
        && project.all(is_project_byte)
        && (1..=theme::ISSUE_KEY_MAX_DIGITS).contains(&number.len())
        && number.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn issue_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, byte) in text.bytes().enumerate().chain(once((text.len(), b' '))) {
        match (start, is_key_byte(byte)) {
            (None, true) => start = Some(index),
            (Some(from), false) => {
                if text.get(from..index).is_some_and(is_issue_key) {
                    ranges.push(from..index);
                }
                start = None;
            }
            (None, false) | (Some(_), true) => {}
        }
    }
    ranges
}

pub fn issue_text(text: impl Into<SharedString>) -> StyledText {
    let text: SharedString = text.into();
    let palette = theme::palette();
    let highlight = HighlightStyle {
        color: Some(rgb(palette.accent).into()),
        background_color: Some(palette.accent_bg.rgba().into()),
        ..HighlightStyle::default()
    };
    let marks: Vec<(Range<usize>, HighlightStyle)> =
        issue_ranges(&text).into_iter().map(|range| (range, highlight)).collect();
    StyledText::new(text).with_highlights(marks)
}
