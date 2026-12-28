use std::ops::Range;

use gitvane_core::issue_references::{ReferenceBinding, parse_issue_references};
use gpui::SharedString;

use super::{Emphasis, PullRequestRowView};

const PULL_REQUEST_ISSUE_KEY_LIMIT: usize = 5;
pub const GITVANE_ISSUE_LINK_SCHEME: &str = "gitvane-issue:";

fn line_bounds(text: &str, at: usize) -> (usize, usize) {
    let start = text.get(..at).and_then(|head| head.rfind('\n')).map_or(0, |index| index + 1);
    let end =
        text.get(at..).and_then(|tail| tail.find('\n')).map_or(text.len(), |index| at + index);
    (start, end)
}

fn backtick_run_open(before: &str) -> bool {
    let mut open_len: Option<usize> = None;
    let mut chars = before.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '`' {
            continue;
        }
        let mut run_len = 1;
        while chars.peek() == Some(&'`') {
            chars.next();
            run_len += 1;
        }
        open_len = match open_len {
            Some(len) if len == run_len => None,
            Some(len) => Some(len),
            None => Some(run_len),
        };
    }
    open_len.is_some()
}

fn inside_inline_code(text: &str, at: usize) -> bool {
    let (start, _) = line_bounds(text, at);
    text.get(start..at).is_some_and(backtick_run_open)
}

fn inside_inline_math(text: &str, at: usize) -> bool {
    let (start, _) = line_bounds(text, at);
    text.get(start..at).is_some_and(|before| before.matches('$').count() % 2 == 1)
}

struct FenceBoundaries(Vec<usize>);

impl FenceBoundaries {
    fn compute(text: &str) -> Self {
        let is_fence = |line: &str| {
            let trimmed = line.trim_start();
            trimmed.starts_with("```") || trimmed.starts_with("~~~")
        };
        let mut boundaries = Vec::new();
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            if is_fence(line.trim_end_matches('\n')) {
                boundaries.push(offset);
            }
            offset += line.len();
        }
        Self(boundaries)
    }

    fn contains(&self, at: usize) -> bool {
        self.0.partition_point(|&boundary| boundary <= at) % 2 == 1
    }
}

fn inside_indented_code_block(text: &str, at: usize) -> bool {
    let (start, _) = line_bounds(text, at);
    text.get(start..at).is_some_and(|before| before.starts_with("    ") || before.starts_with('\t'))
}

fn inside_existing_link(text: &str, range: &Range<usize>) -> bool {
    let (start, end) = line_bounds(text, range.start);
    let Some(before) = text.get(start..range.start) else { return false };
    let Some(after) = text.get(range.end..end) else { return false };
    if before.matches('[').count() <= before.matches(']').count() {
        return false;
    }
    match after.find([']', '[']) {
        Some(index) => after.as_bytes()[index] == b']',
        None => false,
    }
}

fn inside_url(text: &str, at: usize) -> bool {
    let (start, _) = line_bounds(text, at);
    let Some(before) = text.get(start..at) else { return false };
    let token = match before.rfind(|c: char| c.is_whitespace() || c == '(' || c == '<') {
        Some(boundary) => {
            let mut rest = before[boundary..].chars();
            rest.next();
            rest.as_str()
        }
        None => before,
    };
    token.starts_with("http://") || token.starts_with("https://") || token.starts_with("www.")
}

fn is_protected(text: &str, range: &Range<usize>, fences: &FenceBoundaries) -> bool {
    inside_inline_code(text, range.start)
        || inside_inline_math(text, range.start)
        || fences.contains(range.start)
        || inside_indented_code_block(text, range.start)
        || inside_existing_link(text, range)
        || inside_url(text, range.start)
}

pub fn linkify_issue_references(text: &str, binding: ReferenceBinding) -> String {
    let fences = FenceBoundaries::compute(text);
    let mut result = String::with_capacity(text.len());
    let mut cursor = 0;
    for range in issue_ranges(text, binding) {
        if range.start < cursor || is_protected(text, &range, &fences) {
            continue;
        }
        let Some(before) = text.get(cursor..range.start) else { break };
        let Some(matched) = text.get(range.clone()) else { break };
        result.push_str(before);
        result.push('[');
        result.push_str(matched);
        result.push_str("](");
        result.push_str(GITVANE_ISSUE_LINK_SCHEME);
        result.push_str(matched);
        result.push(')');
        cursor = range.end;
    }
    if let Some(rest) = text.get(cursor..) {
        result.push_str(rest);
    }
    result
}

pub fn issue_ranges<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = Range<usize>> + 'a {
    parse_issue_references(text)
        .into_iter()
        .filter(move |reference| reference.is_bound(&binding))
        .map(|reference| reference.range)
}

fn issue_key_texts<'a>(
    text: &'a str,
    binding: ReferenceBinding<'a>,
) -> impl Iterator<Item = &'a str> + 'a {
    issue_ranges(text, binding).filter_map(|range| text.get(range))
}

pub fn comment_issue_ranges(
    text: &str,
    emphasis: &Emphasis,
    binding: ReferenceBinding,
) -> Vec<Range<usize>> {
    emphasis
        .comment_references(text)
        .iter()
        .filter(|reference| reference.is_bound(&binding))
        .map(|reference| reference.range.clone())
        .collect()
}

pub(super) fn referenced_issue_keys<'a>(
    repository_path: &'a str,
    prefixes: &'a [String],
    texts: impl IntoIterator<Item = &'a str>,
) -> Vec<SharedString> {
    let binding = ReferenceBinding { prefixes, provider_path: Some(repository_path) };
    let mut keys: Vec<SharedString> = Vec::new();
    for key in texts.into_iter().flat_map(|text| issue_key_texts(text, binding)) {
        if !keys.iter().any(|known| known.as_str() == key) {
            keys.push(SharedString::from(key.to_owned()));
        }
    }
    keys
}

pub(super) fn merged_issue_keys(
    mut stored: Vec<SharedString>,
    referenced: &[SharedString],
) -> Vec<SharedString> {
    for key in referenced {
        if !stored.contains(key) {
            stored.push(key.clone());
        }
    }
    stored.truncate(PULL_REQUEST_ISSUE_KEY_LIMIT);
    stored
}

#[derive(Default)]
pub struct LinkedIssueKeys {
    row: String,
    repository: String,
    texts: Vec<String>,
    stored: Vec<SharedString>,
    keys: Vec<SharedString>,
}

impl LinkedIssueKeys {
    pub fn of(row: &PullRequestRowView, prefixes: &[String]) -> Self {
        let texts = std::iter::once(row.title.clone()).chain(row.detail.description.clone());
        let mut linked = Self {
            row: row.key.clone(),
            repository: row.repository.clone(),
            texts: texts.collect(),
            ..Self::default()
        };
        linked.bind(prefixes);
        linked
    }

    pub fn bind(&mut self, prefixes: &[String]) {
        let texts = self.texts.iter().map(String::as_str);
        let referenced = referenced_issue_keys(&self.repository, prefixes, texts);
        self.keys = merged_issue_keys(self.stored.clone(), &referenced);
    }

    pub fn add_stored(&mut self, row: &str, stored: Vec<String>) {
        if self.row == row {
            self.stored = stored.into_iter().map(SharedString::from).collect();
            self.keys = merged_issue_keys(self.stored.clone(), &self.keys);
        }
    }

    pub fn keys_of(&self, row: &PullRequestRowView) -> &[SharedString] {
        if self.row == row.key { self.keys.as_slice() } else { &[] }
    }
}
