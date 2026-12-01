use std::collections::BTreeSet;

use gpui::SharedString;
use shared_types::provider::{ProviderReviewComment, ProviderThreadSubject};
use shared_types::{DiffLineOrigin, DiffSide};

use crate::model::{BodySegment, ReviewThread, ReviewThreadComment, ReviewThreadState};
use crate::theme;

pub const HUNK_LINE_LIMIT: usize = 500;
const HUNK_HEADER_PREFIX: &str = "@@ -";
const HUNK_HEADER_MIDDLE: &str = " +";
const HUNK_HEADER_SUFFIX: &str = " @@";
const HUNK_RANGE_SEPARATOR: char = ',';
const NO_NEWLINE_MARK: char = '\\';
const HUNK_MARKS: [(char, DiffLineOrigin); 3] = [
    (' ', DiffLineOrigin::Context),
    ('+', DiffLineOrigin::Addition),
    ('-', DiffLineOrigin::Deletion),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSlot {
    Line { side: DiffSide, line: u32, start: Option<u32> },
    Outdated,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadAnchor {
    pub path: String,
    pub slot: ThreadSlot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkLine {
    pub origin: DiffLineOrigin,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub text: SharedString,
}

pub fn place(comment: &ProviderReviewComment, outdated: bool) -> Option<ThreadAnchor> {
    let path = comment.path.clone()?;
    let slot = match (&comment.subject, outdated) {
        (Some(ProviderThreadSubject::File), _) => ThreadSlot::File,
        (_, true) => ThreadSlot::Outdated,
        _ => line_slot(comment),
    };
    Some(ThreadAnchor { path, slot })
}

fn line_slot(comment: &ProviderReviewComment) -> ThreadSlot {
    let number = |value: Option<u64>| value.and_then(|value| u32::try_from(value).ok());
    match (comment.side, number(comment.line)) {
        (Some(side), Some(line)) => ThreadSlot::Line {
            side,
            line,
            start: number(comment.start_line).filter(|start| *start < line),
        },
        _ => ThreadSlot::Outdated,
    }
}

fn range_start(range: &str) -> Option<u32> {
    range.split(HUNK_RANGE_SEPARATOR).next()?.parse().ok()
}

fn header_starts(line: &str) -> Option<(u32, u32)> {
    let ranges = line.strip_prefix(HUNK_HEADER_PREFIX)?.split_once(HUNK_HEADER_SUFFIX)?.0;
    let (old, new) = ranges.split_once(HUNK_HEADER_MIDDLE)?;
    Some((range_start(old)?, range_start(new)?))
}

fn split_mark(line: &str) -> Option<(DiffLineOrigin, &str)> {
    if line.is_empty() {
        return Some((DiffLineOrigin::Context, line));
    }
    HUNK_MARKS
        .into_iter()
        .find_map(|(mark, origin)| line.strip_prefix(mark).map(|text| (origin, text)))
}

pub fn parse_hunk(hunk: &str) -> Option<Vec<HunkLine>> {
    let mut lines = hunk.lines();
    let (mut old, mut new) = header_starts(lines.next()?)?;
    let mut parsed = Vec::new();
    for line in lines.filter(|line| !line.starts_with(NO_NEWLINE_MARK)) {
        if parsed.len() >= HUNK_LINE_LIMIT {
            return None;
        }
        let (origin, text) = split_mark(line)?;
        let old_lineno = (origin != DiffLineOrigin::Addition).then_some(old);
        let new_lineno = (origin != DiffLineOrigin::Deletion).then_some(new);
        if old_lineno.is_some() {
            old = old.checked_add(1)?;
        }
        if new_lineno.is_some() {
            new = new.checked_add(1)?;
        }
        parsed.push(HunkLine {
            origin,
            old_lineno,
            new_lineno,
            text: SharedString::from(text.to_owned()),
        });
    }
    (!parsed.is_empty()).then_some(parsed)
}

pub fn anchored_original(anchor: &ThreadAnchor, hunk: &[HunkLine]) -> Option<Vec<String>> {
    let ThreadSlot::Line { side, line, start } = anchor.slot else {
        return None;
    };
    let first = start.unwrap_or(line);
    let count = usize::try_from(line.checked_sub(first)?).ok()?.checked_add(1)?;
    if count > HUNK_LINE_LIMIT {
        return None;
    }
    let numbered = |hunk_line: &HunkLine| match (side, hunk_line.origin) {
        (DiffSide::Old, DiffLineOrigin::Context | DiffLineOrigin::Deletion) => hunk_line.old_lineno,
        (DiffSide::New, DiffLineOrigin::Context | DiffLineOrigin::Addition) => hunk_line.new_lineno,
        _ => None,
    };
    let covered: Vec<(u32, &HunkLine)> = hunk
        .iter()
        .filter_map(|hunk_line| Some((numbered(hunk_line)?, hunk_line)))
        .filter(|(number, _)| (first..=line).contains(number))
        .collect();
    let contiguous =
        covered.iter().zip(first..=line).all(|((number, _), expected)| *number == expected);
    (covered.len() == count && contiguous)
        .then(|| covered.iter().map(|(_, hunk_line)| hunk_line.text.to_string()).collect())
}

pub fn hunk_tail(lines: &[HunkLine]) -> &[HunkLine] {
    lines.split_at(lines.len().saturating_sub(theme::INLINE_THREAD_HUNK_ROWS)).1
}

pub fn is_open(thread: &ReviewThread, id: usize, flipped: &BTreeSet<usize>) -> bool {
    (thread.state == ReviewThreadState::Resolved) != flipped.contains(&id)
}

fn segment_rows(segment: &BodySegment) -> usize {
    match segment {
        BodySegment::Markdown(text) => text
            .lines()
            .map(|line| line.chars().count().div_ceil(theme::INLINE_THREAD_WRAP_CHARS).max(1))
            .sum(),
        BodySegment::Suggestion { original, suggested } => {
            1 + original.len() + suggested.len().max(1)
        }
    }
}

fn comment_rows(comment: &ReviewThreadComment) -> usize {
    1 + comment.segments.iter().map(segment_rows).sum::<usize>() + 1
}

pub fn block_rows(thread: &ReviewThread, grouped: bool, open: bool) -> usize {
    if !open {
        return 1;
    }
    let hunk = thread.hunk.as_deref().filter(|_| grouped).map_or(0, |lines| hunk_tail(lines).len());
    let comments: usize = thread.comments.iter().map(comment_rows).sum();
    (1 + hunk + comments).min(theme::INLINE_THREAD_MAX_ROWS)
}
